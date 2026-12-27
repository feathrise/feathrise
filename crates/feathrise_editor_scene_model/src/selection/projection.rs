//! 描边、普通定位和逻辑组取景以同一组当前可见图元为准。
use super::candidates;
use bevy::{prelude::*, ecs::system::SystemParam, gltf::GltfMeshName, camera::primitives::Aabb};
use feathrise_editor_core::{EditorSelectionColor,EditorSettings};
use feathrise_scene_content::supports_selection_outline;
use feathrise_scene_core::author_view::SelectionOutline;

/// 一组局部Aabb经过完整GlobalTransform后的世界轴对齐范围。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacementSelectionFrame {
    pub center: Vec3, // 全部匹配primitive联合世界中心。
    pub size: Vec3,   // 联合世界轴对齐完整尺寸。
}

/// 一个primitive的世界轴对齐极值。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacementWorldBounds {
    minimum: Vec3, // 经过包含潜在剪切的Affine3A后逐轴最小值。
    maximum: Vec3, // 经过包含潜在剪切的Affine3A后逐轴最大值。
}

impl PlacementWorldBounds {
    /// 合并另一个primitive范围，生成完整选中网格联合边界。
    pub fn merge(self, other: Self) -> Self {
        Self {
            minimum: self.minimum.min(other.minimum), // 每轴保留更小世界极值。
            maximum: self.maximum.max(other.maximum), // 每轴保留更大世界极值。
        }
    }

    /// 转为相机和Gizmo共用的中心与完整尺寸。
    pub fn frame(self) -> PlacementSelectionFrame {
        PlacementSelectionFrame {
            center: (self.minimum + self.maximum) * 0.5, // 联合范围几何中心。
            size: self.maximum - self.minimum,           // 不伪造局部旋转或缩放。
        }
    }
}

/// 把局部Aabb八角经过完整世界仿射变换后重新汇总，保留非均匀缩放与父级剪切。
pub fn transformed_placement_bounds(
    global_transform: &GlobalTransform,
    aabb: &Aabb,
) -> PlacementWorldBounds {
    let local_center = Vec3::from(aabb.center); // Bevy Aabb以Vec3A保存局部中心。
    let local_half_extents = Vec3::from(aabb.half_extents); // 取得每轴局部半尺寸。
    let signs = [
        Vec3::new(-1.0, -1.0, -1.0), // 左下后角。
        Vec3::new(-1.0, -1.0, 1.0),  // 左下前角。
        Vec3::new(-1.0, 1.0, -1.0),  // 左上后角。
        Vec3::new(-1.0, 1.0, 1.0),   // 左上前角。
        Vec3::new(1.0, -1.0, -1.0),  // 右下后角。
        Vec3::new(1.0, -1.0, 1.0),   // 右下前角。
        Vec3::new(1.0, 1.0, -1.0),   // 右上后角。
        Vec3::new(1.0, 1.0, 1.0),    // 右上前角。
    ];
    let affine = global_transform.affine(); // 不分解潜在剪切，精确沿用World层级结果。
    let first = affine.transform_point3(local_center + local_half_extents * signs[0]); // 初始化世界极值。
    let (minimum, maximum) = signs.into_iter().skip(1).fold(
        (first, first), // 固定八角计算不随网格顶点数量增长。
        |(minimum, maximum), sign| {
            let corner = affine.transform_point3(local_center + local_half_extents * sign); // 应用完整世界仿射。
            (minimum.min(corner), maximum.max(corner)) // 重新建立世界轴对齐范围。
        },
    );
    PlacementWorldBounds { minimum, maximum } // 调用方再联合全部匹配primitive。
}

pub fn selection_color(settings: Option<&EditorSettings>) -> LinearRgba {
    outline_color(settings.map_or_else(EditorSelectionColor::default, |settings| settings.editor_selection_color))
}

/// 色块、网格编辑和对象描边从同一组颜色取值，沿用原亮橙色作为旧设置的默认值。
pub fn outline_color(color: EditorSelectionColor) -> LinearRgba {
    match color {
        EditorSelectionColor::Orange => SelectionOutline::DEFAULT_COLOR,
        EditorSelectionColor::Yellow => LinearRgba::rgb(1.48, 1.02, 0.018),
        EditorSelectionColor::Green => LinearRgba::rgb(0.12, 1.25, 0.19),
        EditorSelectionColor::Cyan => LinearRgba::rgb(0.025, 1.26, 1.46),
        EditorSelectionColor::Violet => LinearRgba::rgb(0.96, 0.21, 1.51),
        EditorSelectionColor::White => LinearRgba::rgb(1.32, 1.32, 1.32),
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Unavailable { Invalid, Hidden }

/// 对象来源只给出图元身份。轮廓和取景读取同一组可见表面，选中不替换或复制材质。
#[derive(SystemParam)]
pub struct SelectionMeshes<'w, 's> {
    candidates: candidates::Displayed<'w, 's>,
    meshes: Res<'w, Assets<Mesh>>,
    materials: Res<'w, Assets<StandardMaterial>>,
    surfaces: Query<'w, 's, (
        Option<&'static GltfMeshName>, &'static Mesh3d, Option<&'static MeshMaterial3d<StandardMaterial>>,
        &'static GlobalTransform, Option<&'static Aabb>, Option<&'static InheritedVisibility>,
    )>,
}

impl SelectionMeshes<'_, '_> {
    pub fn project(
        &self, entities: impl Iterator<Item = Entity>, expected_name: Option<&str>,
        frame_only: bool, outline: &mut Vec<Entity>,
    ) -> Result<Option<PlacementSelectionFrame>, Unavailable> {
        let mut bounds: Option<PlacementWorldBounds> = None;
        let mut complete = true;
        let mut supported = !frame_only;
        outline.clear();
        for original in entities {
            let Ok(surface @ (name, .., visible)) = self.surfaces.get(original) else {
                outline.clear();
                return Err(Unavailable::Invalid);
            };
            if expected_name.is_some_and(|expected| name.map_or("", |name| name.0.as_str()) != expected) {
                outline.clear();
                return Err(Unavailable::Invalid);
            }
            // 身份始终属于原图元，描边和取景使用当前接管显示的真实表面。
            let (entity, (_, mesh, material, global, aabb, _)) = if visible.is_some_and(|v| !v.get()) {
                let Some(candidate) = self.candidates.visible(original)
                    .and_then(|entity| self.surfaces.get(entity).ok().map(|surface| (entity, surface)))
                else {
                    if expected_name.is_none() { continue; }
                    outline.clear();
                    return Err(Unavailable::Hidden);
                };
                candidate
            } else { (original, surface) };
            if let Some(aabb) = aabb {
                let part = transformed_placement_bounds(global, aabb);
                bounds = Some(bounds.map_or(part, |current| current.merge(part)));
            } else {
                complete = false;
            }
            supported = supported && material.and_then(|handle| self.materials.get(&handle.0))
                .zip(self.meshes.get(&mesh.0))
                .is_some_and(|(material, mesh)| supports_selection_outline(mesh, material));
            if supported { outline.push(entity); }
        }
        // 有变形、裁切或透明材质时整件改用范围，不能只给部分图元描边。
        if !supported { outline.clear(); }
        Ok(bounds.filter(|_| complete).map(PlacementWorldBounds::frame))
    }
}
