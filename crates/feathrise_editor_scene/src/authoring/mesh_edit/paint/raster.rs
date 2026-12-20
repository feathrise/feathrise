//! 画笔固定为屏幕逻辑像素。射线和可见性由工作台的世界网格判定，UV 取未焊接的原图元面角。
use super::super::{MeshElementKind, PaintAction, jobs::check_cancel, mesh_geometry::WorldMesh};
use crate::viewport::placement_move::MoveCamera;
use bevy::prelude::*;
use feathrise_editor_animation_model::data::GlbStructure;
use image::{Rgba, RgbaImage};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    io::{BufReader, Cursor},
    sync::atomic::{AtomicBool, Ordering},
};

pub(in crate::authoring::mesh_edit) struct Stroke {
    pub camera: MoveCamera,
    pub points: Vec<Vec2>,
    pub radius: f32,
    pub color: [u8; 3],
    pub mode: PaintAction,
    pub mirror: Option<Mat4>,
    pub node: usize,
    pub expected: usize,
}

fn white() -> RgbaImage {
    RgbaImage::from_pixel(512, 512, Rgba([255; 4]))
}

pub(super) fn blank(cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    encode(&white(), cancel)
}

/// 选图验证和吸色共用读取边界。解码器取得整段压缩数据后可能不再读流，
/// 等它返回再核对一次，取消的结果不能触发后续颜色转换或文档修改。
pub(in crate::authoring::mesh_edit) fn decode(bytes: &[u8], format: image::ImageFormat,
    cancel: &AtomicBool) -> Result<image::DynamicImage, String> {
    let input = feathrise_editor_assets::files::CancelRead {
        inner: Cursor::new(bytes),
        cancelled: Some(cancel),
    };
    let image = image::load(BufReader::new(input), format).map_err(|e| format!("无法读取贴图，{e}"))?;
    check_cancel(cancel)?;
    Ok(image)
}

fn encode(image: &RgbaImage, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    check_cancel(cancel)?;
    let mut png = Cursor::new(Vec::new());
    image
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    check_cancel(cancel)?;
    Ok(png.into_inner())
}

struct Canvas {
    image: RgbaImage,
    uv: Vec<Vec2>,
    wrap: [u32; 2],
    changed: bool,
}

struct Triangle {
    points: [Vec3; 3],
    pixels: [Vec2; 3],
}

impl Triangle {
    /// 世界坐标投影到三角所在平面，两个梯度同时给出世界半径在纹理上的包围盒。
    fn projection(&self, center: Vec3, radius: f32) -> Option<(Vec2, Vec2)> {
        let [a, b, c] = self.points;
        let (u, v) = (b - a, c - a);
        let normal = u.cross(v);
        let length = normal.length();
        if length == 0. || normal.dot(center - a).abs() > (radius + 1e-5) * length {
            return None;
        }
        let gu = v.cross(normal) / length.powi(2);
        let gv = normal.cross(u) / length.powi(2);
        let [start, right, end] = self.pixels;
        let (s, t) = (right - start, end - start);
        let x = gu * s.x + gv * t.x;
        let y = gu * s.y + gv * t.y;
        let point = start + Vec2::new(x.dot(center - a), y.dot(center - a));
        let span = Vec2::new(x.length(), y.length()) * radius;
        (point.is_finite() && span.is_finite()).then_some((point, span))
    }
}

impl Canvas {
    fn open(draft: &GlbStructure, stroke: &Stroke, primitive: usize, cancel: &AtomicBool) -> Result<Self, String> {
        let mut uv = draft
            .primitive_uv_cancellable(stroke.node, primitive, cancel)?
            .ok_or("命中面没有 UV0，请先展开 UV")?;
        check_cancel(cancel)?;
        let (bytes, factor, wrap) =
            draft.base_paint_source(stroke.node, stroke.expected, primitive)?;
        let mut image = if let Some(bytes) = bytes {
            let format = image::guess_format(&bytes).map_err(|e| format!("无法识别基础色贴图，{e}"))?;
            decode(&bytes, format, cancel)?.into_rgba8()
        } else {
            white()
        };
        check_cancel(cancel)?;
        if image.width() == 0 || image.height() == 0 {
            return Err("基础色贴图为空".into());
        }
        if factor != [1.; 4] {
            // glTF 基础色因子为线性值，基础色图的 RGB 则以 sRGB 存储。保留未绘制像素的显示颜色。
            for (i, Rgba([r, g, b, a])) in image.pixels_mut().enumerate() {
                if i % 4096 == 0 { check_cancel(cancel)?; }
                let old = Color::srgba_u8(*r, *g, *b, *a).to_linear();
                let linear = LinearRgba::new(
                    old.red * factor[0],
                    old.green * factor[1],
                    old.blue * factor[2],
                    old.alpha * factor[3],
                );
                [*r, *g, *b, *a] = Srgba::from(linear).to_u8_array();
            }
        }
        let size = Vec2::new(image.width() as f32, image.height() as f32);
        for (i, point) in uv.iter_mut().enumerate() {
            if i % 4096 == 0 { check_cancel(cancel)?; }
            *point *= size;
        }
        Ok(Self {
            image,
            uv,
            wrap,
            changed: false,
        })
    }

    fn triangle(&self, mesh: &WorldMesh, face: usize) -> Triangle {
        let corners = mesh.source_faces()[face].corners;
        let indices = mesh.native_triangle(face).expect("每个绘制三角都保留其几何来源");
        Triangle {
            points: indices.map(|i| mesh.vertices[i]),
            pixels: corners.map(|i| self.uv[i]),
        }
    }

    fn address(&self, p: Vec2) -> (u32, u32) {
        let axis = |p: f32, n: u32, wrap: u32| {
            let n = i64::from(n);
            let p = p.floor() as i64;
            (match wrap {
                33071 => p.clamp(0, n - 1), // CLAMP_TO_EDGE
                33648 => {
                    let i = p.rem_euclid(n * 2);
                    i.min(n * 2 - 1 - i)
                }
                _ => p.rem_euclid(n),
            }) as u32
        };
        (
            axis(p.x, self.image.width(), self.wrap[0]),
            axis(p.y, self.image.height(), self.wrap[1]),
        )
    }

    fn put(&mut self, uv: Vec2, color: Rgba<u8>) {
        let (x, y) = self.address(uv);
        if self.image[(x, y)] != color {
            self.image[(x, y)] = color;
            self.changed = true;
        }
    }

    fn fill(&mut self, uv: Vec2, color: Rgba<u8>, cancel: &AtomicBool) -> Result<(), String> {
        let seed = self.address(uv);
        let before = self.image[seed];
        if before == color {
            return Ok(());
        }
        self.changed = true;
        self.image[seed] = color;
        let mut pending = vec![seed];
        while let Some((x, y)) = pending.pop() {
            check_cancel(cancel)?;
            for (nx, ny) in [
                (x.wrapping_sub(1), y),
                (x + 1, y),
                (x, y.wrapping_sub(1)),
                (x, y + 1),
            ] {
                if nx < self.image.width()
                    && ny < self.image.height()
                    && self.image[(nx, ny)] == before
                {
                    self.image[(nx, ny)] = color;
                    pending.push((nx, ny));
                }
            }
        }
        Ok(())
    }

    /// 从目标像素中心反算原三角重心。相邻 UV 岛即使贴得很近也不能被一个圆斑误涂。
    fn stamp(
        &mut self,
        triangle: Triangle,
        center: Vec3,
        radius: f32,
        color: Rgba<u8>,
        cancel: &AtomicBool,
        visible: impl Fn(Vec3) -> bool,
    ) {
        let Some((pixel, reach)) = triangle.projection(center, radius) else {
            return;
        };
        let [a, b, c] = triangle.pixels;
        let basis = Mat2::from_cols(b - a, c - a);
        if basis.determinant() == 0. {
            return;
        }
        let inverse = basis.inverse();
        // 重复采样只需访问临近的完整镜像周期，不能让巨大 UV 数值撑开循环。
        let extent =
            reach.min(Vec2::new(self.image.width() as f32, self.image.height() as f32) * 2.);
        let min = (pixel - extent).max(a.min(b).min(c)).floor().as_ivec2();
        let max = (pixel + extent).min(a.max(b).max(c)).ceil().as_ivec2();
        let [origin, right, end] = triangle.points;
        for y in min.y..max.y {
            for x in min.x..max.x {
                if cancel.load(Ordering::Relaxed) { return; }
                let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                let w = inverse * (p - a);
                if w.min_element() < 0. || w.x + w.y > 1. {
                    continue;
                }
                let position = origin + (right - origin) * w.x + (end - origin) * w.y;
                if position.distance_squared(center) <= radius * radius && visible(position) {
                    self.put(p, color);
                }
            }
        }
    }
}

impl Stroke {
    pub(in crate::authoring::mesh_edit) fn sample(
        &self,
        draft: &GlbStructure,
        mesh: &WorldMesh,
        cancel: &AtomicBool,
    ) -> Result<[u8; 3], String> {
        check_cancel(cancel)?;
        let hit = mesh.surface_hit(*self.camera, self.points[0], Mat4::IDENTITY, Some(cancel));
        check_cancel(cancel)?;
        let hit = hit.ok_or("没有命中模型")?;
        let (face, point) = (hit.triangle, hit.point());
        let primitive = mesh.source_faces().get(face).ok_or("缺少源图元")?.primitive;
        let canvas = Canvas::open(draft, self, primitive, cancel)?;
        let (uv, _) = canvas
            .triangle(mesh, face)
            .projection(point, 0.)
            .ok_or("命中面无法投影")?;
        let [r, g, b, _] = canvas.image[canvas.address(uv)].0;
        Ok([r, g, b])
    }

    pub(in crate::authoring::mesh_edit) fn apply(
        &self,
        draft: &mut GlbStructure,
        mesh: &WorldMesh,
        cancel: &AtomicBool,
    ) -> Result<bool, String> {
        let faces = mesh.source_faces();
        let size = self.camera.size * self.camera.inverse_scale;
        let reflection = self
            .mirror
            .map(|world| world * Mat4::from_scale(Vec3::new(-1., 1., 1.)) * world.inverse());
        if reflection.is_some_and(|m| !m.is_finite()) {
            return Err("无法计算模型 X 镜像".into());
        }
        let erase = self.mode == PaintAction::Erase;
        let [r, g, b] = self.color;
        let color = Rgba(if erase { [0; 4] } else { [r, g, b, 255] });
        let mut canvases = BTreeMap::new();
        let mut dab = |cursor| -> Result<(), String> {
            for mirror in std::iter::once(Mat4::IDENTITY).chain(reflection) {
                check_cancel(cancel)?;
                let Some(hit) = mesh.surface_hit(*self.camera, cursor, mirror, Some(cancel)) else {
                    check_cancel(cancel)?;
                    continue;
                };
                let (face, point) = (hit.triangle, hit.point());
                let part = faces[face].primitive;
                let canvas = match canvases.entry(part) {
                    Entry::Vacant(slot) => slot.insert(Canvas::open(draft, self, part, cancel)?),
                    Entry::Occupied(slot) => slot.into_mut(),
                };
                let (uv, _) = canvas
                    .triangle(mesh, face)
                    .projection(point, 0.)
                    .ok_or("命中面无法投影")?;
                if self.mode == PaintAction::Fill {
                    canvas.fill(uv, color, cancel)?;
                    continue;
                }
                // 低分辨率图集上，命中点附近可能没有任何像素中心，先保证目标像素被绘制。
                canvas.put(uv, color);
                let Some([a, b, _, _]) = self.camera.screen_square(point, self.radius) else {
                    continue;
                };
                let radius = a.distance(b) * 0.5;
                let Some(center) = self.camera.project(point) else {
                    continue;
                };
                let extent = Vec2::splat(self.radius) / size;
                mesh.visit_while(
                    MeshElementKind::Face,
                    *self.camera,
                    center - extent,
                    center + extent,
                    |polygon| {
                        // 屏幕索引以编辑面为单位。逐个检查组成三角，防止跨越内部对角线时笔触断裂。
                        let Some(range) = mesh.face_triangle_range(polygon) else { return true; };
                        for candidate in range {
                            if cancel.load(Ordering::Relaxed) { return false; }
                            if faces[candidate].primitive != part { continue; }
                            canvas.stamp(canvas.triangle(mesh, candidate), point, radius, color, cancel, |world| {
                                if mirror == Mat4::IDENTITY {
                                    return mesh.visible_checked(*self.camera, world, Some(cancel));
                                }
                                self.camera
                                    .project(mirror.transform_point3(world))
                                    .and_then(|cursor| mesh.surface_hit(*self.camera, cursor, mirror, Some(cancel)))
                                    .is_some_and(|hit| hit.triangle == candidate)
                            });
                        }
                        true
                    },
                );
                check_cancel(cancel)?;
            }
            Ok(())
        };
        let mut last = self.points[0];
        dab(last)?;
        if self.mode != PaintAction::Fill {
            for &cursor in &self.points[1..] {
                let steps =
                    (((cursor - last) * size).length() / (self.radius * 0.5)).ceil() as usize;
                for i in 1..=steps {
                    dab(last.lerp(cursor, i as f32 / steps as f32))?;
                }
                last = cursor;
            }
        }
        if canvases.is_empty() {
            return Err("未命中模型，请在表面绘制".into());
        }
        let mut parts = Vec::new();
        for (primitive, canvas) in canvases {
            if canvas.changed {
                parts.push((primitive, encode(&canvas.image, cancel)?, erase));
            }
        }
        check_cancel(cancel)?;
        draft.paint_base_textures(self.node, self.expected, parts)
    }
}

#[test]
fn cancelled_image_decode_does_not_return_pixels() {
    let bytes = blank(&AtomicBool::new(false)).unwrap();
    let cancel = AtomicBool::new(true);
    assert!(decode(&bytes, image::ImageFormat::Png, &cancel).is_err());
}

#[cfg(test)]
pub(in crate::authoring::mesh_edit) fn unwrapped_boxes()
    -> Result<(GlbStructure, feathrise_scene_content::ScenePlacementsAsset), String> {
    use feathrise_scene_content::{SCENE_SCHEMA_VERSION, ScenePlacementsAsset, write_scene_placements_glb};
    use feathrise_editor_animation_model::data::MeshSurfaceEdit;
    use serde_json::json;
    let boxes = ["box", "neighbor"].into_iter().map(|id| json!({
        "id": id, "asset_target": {"kind":"cuboid", "size_mm":[1000,1000,1000],
            "color_srgb":[128,128,128], "roughness_milli":500, "collision":true},
        "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]
    })).collect::<Vec<_>>();
    let original: ScenePlacementsAsset = serde_json::from_value(json!({
        "schema_version":SCENE_SCHEMA_VERSION, "scene_id":"SCENE-brush", "placements":boxes
    })).unwrap();
    let scene = GlbStructure::from_bytes(&write_scene_placements_glb(&original, "scene.glb", None)?)?;
    let scene = scene.edit_surface_transaction(1, |draft| {
        draft.edit_mesh_surface(1, draft.node(1)?.mesh.unwrap(),
            &(0..12).map(|i| (0, i)).collect::<Vec<_>>(), MeshSurfaceEdit::Unwrap)
    })?.unwrap();
    Ok((scene, original))
}

#[test]
fn scene_surface_brush_reuses_owned_png_across_both_triangles_of_a_quad() -> Result<(), String> {
    use feathrise_scene_content::read_scene_placements;
    let cancel = AtomicBool::new(false);
    let (mut scene, original) = unwrapped_boxes()?;
    let (expected, parts, _, editing) = crate::authoring::source_glbs::read_editable_geometry(&scene, 1, &cancel)?;
    let mesh = super::super::mesh_geometry::native_edit_mesh(&parts, None, Mat4::IDENTITY, editing)?;
    assert_eq!(mesh.faces().len(), 6);
    let camera = MoveCamera::from_projection(&Projection::Perspective(PerspectiveProjection::default()),
        &GlobalTransform::from_translation(Vec3::Z * 2.), Vec2::splat(512.), 1.).unwrap();
    let mut points = Vec::new();
    for i in 0..12 {
        let [a, b, c] = mesh.native_triangle(i).unwrap().map(|j| mesh.vertices[j]);
        if [a, b, c].iter().all(|v| v.z > 0.) {
            let point = camera.project((a + b + c) / 3.).unwrap();
            assert_eq!(mesh.surface_hit(*camera, point, Mat4::IDENTITY, Some(&cancel)).unwrap().triangle, i);
            points.push(point);
        }
    }
    assert_eq!(points.len(), 2);
    let mut allocations = None;
    let mut strokes = Vec::new();
    for (point, color) in points.into_iter().zip([[224, 32, 24], [12, 96, 205]]) {
        let stroke = Stroke { camera, points: vec![point], color, mode: PaintAction::Brush, radius: 5.,
            node: 1, expected, mirror: None };
        assert!(stroke.sample(&scene, &mesh, &AtomicBool::new(true)).is_err());
        let changed = scene.edit_surface_transaction(1, |draft| stroke.apply(draft, &mesh, &cancel))?.unwrap();
        let bytes = changed.encode()?;
        let glb = bevy::gltf::gltf::Gltf::from_slice(&bytes).unwrap();
        let count = (glb.images().len(), glb.textures().len(), glb.materials().len(), glb.views().len());
        assert_eq!(count.0, 1);
        assert_eq!(*allocations.get_or_insert(count), count);
        assert_eq!(read_scene_placements(&bytes, "scene.glb")?.placements[1], original.placements[1]);
        scene = GlbStructure::from_bytes(&bytes)?;
        strokes.push(stroke);
        for actual in &strokes { assert_eq!(actual.sample(&scene, &mesh, &cancel)?, actual.color); }
    }
    Ok(())
}
