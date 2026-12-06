//! 视口墙面复用单位立方体与透明材质。可见段使用已有筛选预算，预览不安装碰撞。
use crate::{components::SceneEditorOwnedEntity, viewport::SCENE_EDITOR_BRUSH_RENDER_LAYER};
use bevy::{
    camera::visibility::RenderLayers,
    ecs::system::SystemParam,
    light::{NotShadowCaster, NotShadowReceiver},
    prelude::*,
};
use super::BoundaryShape;

#[derive(Default)]
struct Pool {
    mesh: Handle<Mesh>,
    materials: Vec<Handle<StandardMaterial>>,
    slots: Vec<Entity>,
    used: usize,
    previous: usize,
    spawned: usize,
}

#[derive(Component)]
struct Face;

#[derive(SystemParam)]
pub(crate) struct Faces<'w, 's> {
    commands: Commands<'w, 's>,
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: ResMut<'w, Assets<StandardMaterial>>,
    nodes: Query<
        'w,
        's,
        (
            &'static mut Transform,
            &'static mut Visibility,
            &'static mut MeshMaterial3d<StandardMaterial>,
        ),
        With<Face>,
    >,
    pool: Local<'s, Pool>,
}

impl Faces<'_, '_> {
    pub(super) fn begin(&mut self) {
        self.pool.previous = self.pool.used;
        self.pool.used = 0;
        self.pool.spawned = 0;
    }
    pub(super) fn end(&mut self) {
        for slot in self.pool.used..self.pool.previous {
            if let Ok((_, mut visible, _)) = self.nodes.get_mut(self.pool.slots[slot]) {
                visible.set_if_neq(Visibility::Hidden);
            }
        }
    }
    pub(super) fn segment(
        &mut self,
        start: [f32; 2],
        end: [f32; 2],
        path: BoundaryShape,
        selected: bool,
    ) {
        let a = Vec2::from_array(start);
        let b = Vec2::from_array(end);
        let delta = b - a;
        let length = delta.length();
        let height = path.top - path.bottom;
        if length <= 0. || height <= 0. {
            return;
        }
        let center = (a + b) * 0.5;
        let transform = Transform::from_xyz(center.x, path.bottom + height * 0.5, center.y)
            .with_rotation(Quat::from_rotation_y(-delta.y.atan2(delta.x)))
            .with_scale(Vec3::new(length + path.thickness, height, path.thickness));
        if self.pool.materials.is_empty() {
            self.pool.mesh = self.meshes.add(Cuboid::default());
            for color in [
                Color::srgba(0.02, 0.57, 0.68, 0.38),
                Color::srgba(0.02, 0.38, 0.72, 0.62),
            ] {
                self.pool
                    .materials
                    .push(self.materials.add(StandardMaterial {
                        base_color: color,
                        unlit: true,
                        alpha_mode: AlphaMode::Blend,
                        ..default()
                    }));
            }
        }
        let material = self.pool.materials[usize::from(selected)].clone();
        let slot = self.pool.used;
        if let Some(&entity) = self.pool.slots.get(slot)
            && let Ok((mut pose, mut visible, mut surface)) = self.nodes.get_mut(entity)
        {
            pose.set_if_neq(transform);
            visible.set_if_neq(Visibility::Inherited);
            if surface.0 != material {
                surface.0 = material;
            }
        } else {
            if self.pool.spawned == 64 {
                return;
            } // 新视野分帧登记，稳定帧直接复用已有实例。
            let entity = self
                .commands
                .spawn((
                    Face,
                    Name::new("编辑器空气墙面"),
                    SceneEditorOwnedEntity,
                    Mesh3d(self.pool.mesh.clone()),
                    MeshMaterial3d(material),
                    transform,
                    RenderLayers::layer(SCENE_EDITOR_BRUSH_RENDER_LAYER),
                    feathrise_scene_core::view::CameraRaycastIgnore,
                    NotShadowCaster,
                    NotShadowReceiver,
                    Pickable::IGNORE,
                ))
                .id();
            if slot == self.pool.slots.len() {
                self.pool.slots.push(entity);
            } else {
                self.pool.slots[slot] = entity;
            }
            self.pool.spawned += 1;
        }
        self.pool.used += 1;
    }
}
