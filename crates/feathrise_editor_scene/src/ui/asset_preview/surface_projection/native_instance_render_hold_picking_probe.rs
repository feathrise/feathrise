//! 使用同一原生相机的 GPU 像素与 Bevy 射线，证明实例持有和静置蒙皮需要共同的拾取票据。

use super::{CaptureFrame, Fixture};
use bevy::{
    ecs::system::RunSystemOnce,
    picking::prelude::{MeshRayCast, MeshRayCastSettings},
    prelude::*,
};

pub(super) struct PickingWitness {
    rigid_screen: Vec2,
}

impl PickingWitness {
    pub(super) fn before(app: &mut App, fixture: &Fixture, frame: &CaptureFrame) -> Self {
        let world = app.world_mut();
        let (camera, camera_world) = observer_camera(world);
        let center = |world: &World, entity| {
            camera
                .world_to_viewport(
                    &camera_world,
                    world.get::<GlobalTransform>(entity).unwrap().translation(),
                )
                .unwrap()
        };
        let rigid_screen = center(world, fixture.selected);
        let bind_screen = center(world, fixture.skinned);
        let visible_skin = frame.skin_center.unwrap() + Vec2::splat(0.5);
        let cast = |world: &mut World, screen, entity| {
            let ray = camera.viewport_to_world(&camera_world, screen).unwrap();
            raw_hit(world, ray, entity)
        };
        assert!(cast(world, rigid_screen, fixture.selected).is_some());
        assert!(cast(world, bind_screen, fixture.skinned).is_some());
        // 同一台相机看见了蓝色蒙皮，默认射线仍命中绑定网格的原位置。
        assert!(
            cast(world, visible_skin, fixture.skinned).is_none(),
            "裸 MeshRayCast 意外命中了 GPU 蒙皮位置，应重查显示与拾取假设"
        );
        Self { rigid_screen }
    }

    pub(super) fn during_hold(&self, app: &mut App, fixture: &Fixture, frame: &CaptureFrame) {
        assert!(frame.held.is_some());
        assert_eq!(frame.red_halves[0][0], 0);
        assert!(frame.skin_center.is_none());
        let world = app.world_mut();
        let (camera, camera_world) = observer_camera(world);
        let ray = camera
            .viewport_to_world(&camera_world, self.rigid_screen)
            .unwrap();
        assert!(
            raw_hit(world, ray, fixture.selected).is_some(),
            "检查现有射线能否穿过 RenderWorld 的实例持有；产品拾取必须消费同一屏障"
        );
    }

    pub(super) fn after(app: &mut App, fixture: &Fixture, frame: &CaptureFrame) {
        assert!(frame.held.is_none());
        let world = app.world_mut();
        let (camera, camera_world) = observer_camera(world);
        // 该夹具一根骨骼以 100% 权重驱动矩形。中心先应用默认形态，再用真实逆绑定和已恢复关节。
        let posed_center = Vec3::new(-0.22, 0.45, 0.05) + Vec3::X * 0.11 + Vec3::Y * (0.25 * 0.4);
        let expected = camera
            .world_to_viewport(&camera_world, posed_center)
            .unwrap();
        let actual = frame.skin_center.unwrap() + Vec2::splat(0.5);
        assert!(
            actual.distance(expected) < 1.5,
            "完整恢复的像素应同时包含默认形态及非单位静置蒙皮：{actual:?}，预期 {expected:?}"
        );
        let ray = camera.viewport_to_world(&camera_world, actual).unwrap();
        assert!(
            raw_hit(world, ray, fixture.skinned).is_none(),
            "静置后的裸射线仍应揭示绑定和显示位置的差异"
        );
    }
}

fn observer_camera(world: &mut World) -> (Camera, GlobalTransform) {
    let mut cameras = world.query::<(&Camera, &GlobalTransform)>();
    let (camera, transform) = cameras
        .iter(world)
        .find(|(camera, _)| camera.order == 0)
        .expect("夹具的第一台观察相机");
    (camera.clone(), *transform)
}

fn raw_hit(world: &mut World, ray: Ray3d, subject: Entity) -> Option<Vec3> {
    world
        .run_system_once(move |mut picking: MeshRayCast| {
            let only_source = |entity| entity == subject;
            let settings = MeshRayCastSettings::default().with_filter(&only_source);
            picking
                .cast_ray(ray, &settings)
                .first()
                .map(|(_, hit)| hit.point)
        })
        .unwrap()
}
