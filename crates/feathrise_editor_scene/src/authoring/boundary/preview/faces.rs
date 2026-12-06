//! 草稿段绘制双面矩形，完成网格使用普通网格的渲染配方。
use crate::{components::SceneEditorOwnedEntity, viewport::SCENE_EDITOR_BRUSH_RENDER_LAYER};
use bevy::{
    camera::visibility::RenderLayers,
    ecs::system::SystemParam,
    light::{NotShadowCaster, NotShadowReceiver},
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use feathrise_scene_content::EditableMeshGeometry;
use std::collections::HashMap;
use super::BoundaryShape;

#[derive(Default)]
struct Pool {
    rectangle: Handle<Mesh>,
    surfaces: HashMap<EditableMeshGeometry, (Handle<Mesh>, bool)>,
    preparing: Option<(EditableMeshGeometry, Task<Mesh>)>,
    prepared_this_frame: usize,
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
            &'static mut Mesh3d,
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
        self.pool.prepared_this_frame = 0;
        for (_, used) in self.pool.surfaces.values_mut() { *used = false; }
        let ready = self.pool.preparing.as_mut().and_then(|(_, task)| check_ready(task));
        if let Some(mesh) = ready {
            let (geometry, _) = self.pool.preparing.take().expect("已完成的墙面任务");
            self.pool.surfaces.insert(geometry, (self.meshes.add(mesh), false));
        }
    }
    pub(super) fn end(&mut self) {
        for slot in self.pool.used..self.pool.previous {
            if let Ok((_, mut visible, _, mut mesh)) = self.nodes.get_mut(self.pool.slots[slot]) {
                visible.set_if_neq(Visibility::Hidden);
                if mesh.0 != self.pool.rectangle {
                    mesh.0 = self.pool.rectangle.clone();
                    self.commands.entity(self.pool.slots[slot]).remove::<bevy::camera::primitives::Aabb>();
                }
            }
        }
        self.pool.surfaces.retain(|_, (_, used)| *used);
    }

    pub(super) fn surface(&mut self, geometry: &EditableMeshGeometry, transform: Transform, selected: bool) {
        let mesh = if let Some((handle, used)) = self.pool.surfaces.get_mut(geometry) {
            *used = true;
            handle.clone()
        } else if geometry.vertex_count() <= 64 {
            if self.pool.prepared_this_frame >= 64 { return; }
            self.pool.prepared_this_frame += 1;
            let mesh = self.meshes.add(feathrise_scene::editable_mesh_mesh(geometry.clone()));
            self.pool.surfaces.insert(geometry.clone(), (mesh.clone(), true));
            mesh
        } else {
            // 密集网格的配方和 BVH 均为共享只读数据。后台只准备一个可见候选。
            if self.pool.preparing.is_none() {
                let source = geometry.clone();
                self.pool.preparing = Some((geometry.clone(), AsyncComputeTaskPool::get().spawn(async move {
                    feathrise_scene::editable_mesh_mesh(source)
                })));
            }
            return;
        };
        self.draw(mesh, transform, selected);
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
            .with_scale(Vec3::new(length, height, 1.0));
        if self.pool.rectangle == Handle::default() {
            self.pool.rectangle = self.meshes.add(Rectangle::default());
        }
        self.draw(self.pool.rectangle.clone(), transform, selected);
    }

    fn draw(&mut self, mesh: Handle<Mesh>, transform: Transform, selected: bool) {
        if self.pool.materials.is_empty() {
            for color in [
                Color::srgba(0.02, 0.57, 0.68, 0.38),
                Color::srgba(0.02, 0.38, 0.72, 0.62),
            ] {
                self.pool
                    .materials
                    .push(self.materials.add(StandardMaterial {
                        base_color: color,
                        unlit: true,
                        cull_mode: None,
                        double_sided: true,
                        alpha_mode: AlphaMode::Blend,
                        ..default()
                    }));
            }
        }
        let material = self.pool.materials[usize::from(selected)].clone();
        let slot = self.pool.used;
        if let Some(&entity) = self.pool.slots.get(slot)
            && let Ok((mut pose, mut visible, mut surface, mut current_mesh)) = self.nodes.get_mut(entity)
        {
            pose.set_if_neq(transform);
            visible.set_if_neq(Visibility::Inherited);
            if current_mesh.0 != mesh {
                current_mesh.0 = mesh;
                self.commands.entity(entity).remove::<bevy::camera::primitives::Aabb>();
            }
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
                    Mesh3d(mesh),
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
