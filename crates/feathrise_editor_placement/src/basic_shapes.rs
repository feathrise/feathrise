//! 固定网格只在启动时创建一次，预览每帧依据同一落点、尺寸与材质调整。
use bevy::{camera::visibility::RenderLayers, prelude::*};
use feathrise_editor_scene_model::{
    placement::BasicShapePreview, viewport::SCENE_EDITOR_BRUSH_RENDER_LAYER,
};

#[derive(Component)]
pub struct CuboidGhost;

#[derive(Component)]
pub struct PlaneGhost;

pub fn setup_preview(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let mut mesh = Mesh::from(Cuboid::new(2.0, 2.0, 2.0));
    if let Some(bevy::mesh::VertexAttributeValues::Float32x3(normals)) =
        mesh.attribute(Mesh::ATTRIBUTE_NORMAL)
    {
        let colors = normals
            .iter()
            .map(|normal| {
                let shade = if normal[1] > 0.5 {
                    1.0
                } else if normal[1] < -0.5 {
                    0.55
                } else if normal[0].abs() > 0.5 {
                    0.70
                } else {
                    0.85
                };
                [shade, shade, shade, 1.0]
            })
            .collect::<Vec<[f32; 4]>>();
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    } // 固定24顶点按法线区分面色阶，夜间无光时也能看清半透明盒体的体积。
    commands.spawn((
        Name::new("编辑器立方体点放预览"),
        CuboidGhost,
        Mesh3d(meshes.add(mesh)),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::srgba(0.50, 0.67, 0.79, 0.40),
            alpha_mode: AlphaMode::Blend,
            perceptual_roughness: 0.7,
            unlit: true, // 点放意图不受夜晚、曝光或缺少场景灯光影响。
            ..default()
        })),
        Transform::IDENTITY,
        Visibility::Hidden,
        RenderLayers::layer(SCENE_EDITOR_BRUSH_RENDER_LAYER),
        bevy::light::NotShadowCaster,
        bevy::light::NotShadowReceiver,
    )); // 全会话只分配24顶点盒网格与一份材质，逐帧只改固定变换和显隐。
    commands.spawn((
        Name::new("编辑器平面点放预览"),
        PlaneGhost,
        Mesh3d(meshes.add(Plane3d::default().mesh().size(2.0, 2.0))),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::srgba(0.50, 0.67, 0.79, 0.40),
            alpha_mode: AlphaMode::Blend,
            perceptual_roughness: 0.7,
            unlit: true,
            double_sided: true,
            cull_mode: None, // 单层面从下方同样可见，不用零高度盒体代替。
            ..default()
        })),
        Transform::IDENTITY,
        Visibility::Hidden,
        RenderLayers::layer(SCENE_EDITOR_BRUSH_RENDER_LAYER),
        bevy::light::NotShadowCaster,
        bevy::light::NotShadowReceiver,
    ));
}

pub fn update_preview(
    preview: Res<BasicShapePreview>,
    mut ghost: Query<
        (
            &mut Transform,
            &mut Visibility,
            &MeshMaterial3d<StandardMaterial>,
            Option<&PlaneGhost>,
        ),
        Or<(With<CuboidGhost>, With<PlaneGhost>)>,
    >,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    for (mut transform, mut visibility, material, plane) in &mut ghost {
        let shape = preview.target.as_ref().and_then(|target| match target {
            feathrise_scene_content::ScenePlacementAssetTarget::Cuboid {
                size_mm,
                color_srgb,
                roughness_milli,
                ..
            } => plane.is_none().then_some((
                Vec3::from_array(size_mm.map(|size| size as f32 * 0.001)),
                *color_srgb,
                *roughness_milli,
            )),
            feathrise_scene_content::ScenePlacementAssetTarget::EditableMesh {
                geometry,
                color_srgb,
                roughness_milli,
                ..
            } if plane.is_some() && geometry.is_open() => {
                let (min, max) = geometry.bounds_half_mm();
                Some((
                    Vec3::new(
                        (max[0] - min[0]) as f32 * 0.0005,
                        0.0,
                        (max[2] - min[2]) as f32 * 0.0005,
                    ),
                    *color_srgb,
                    *roughness_milli,
                ))
            }
            _ => None,
        });
        let visible = preview
            .point
            .zip(shape)
            .map(|(point, (size, _, _))| point + Vec3::Y * size.y * 0.5);
        let next = if visible.is_some() {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if *visibility != next {
            *visibility = next;
        }
        if let Some(point) = visible
            && transform.translation != point
        {
            transform.translation = point;
        }
        if let Some((size, color, roughness)) = shape {
            let scale = (size * 0.5).with_y(if plane.is_some() { 1.0 } else { size.y * 0.5 }); // 固定2米来源只改变换；平面保留非零法向缩放。
            if transform.scale != scale {
                transform.scale = scale;
            }
            if let Some(mut material) = materials.get_mut(&material.0) {
                let next_color = Color::srgba(
                    color[0] as f32 / 255.0,
                    color[1] as f32 / 255.0,
                    color[2] as f32 / 255.0,
                    0.40,
                );
                if material.base_color != next_color {
                    material.base_color = next_color;
                }
                let next_roughness = roughness as f32 * 0.001;
                if material.perceptual_roughness != next_roughness {
                    material.perceptual_roughness = next_roughness;
                }
            }
        }
    }
}
