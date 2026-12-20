//! 角色验收的建模步骤。以工作台坐标选面，逐笔调用生产切割、区域挤出、缩放、UV 和材质写入。
//! 所有操作在验收后台执行，只接受文件服务刚创建的空 GLB，不导入现成模型或骨架。
use super::{
    selection::MeshSelection,
    mesh_geometry::{WorldMesh, native_edit_mesh},
};
use feathrise_editor_mesh_model::{MeshOperations, surface::Stroke};
use crate::{authoring::source_glbs, ui::terrain_objects::tree_shape_target};
use bevy::prelude::*;
use feathrise_editor_animation_model::data::{
    AnimationDocument, GlbStructure, MeshSurfaceEdit, PrimitivePositionEdit, PrimitivePositionTransform,
    PrimitiveTopologyEdit,
};
use std::{io::Cursor, path::Path, sync::Arc};

// 角色的正面只占展开图的一小格，给笔迹留出足够纹素，避免镜像的两条衣襟合成色块。
const SHIRT_EDGE: u32 = 1024;

const THREAD: [u8; 3] = super::SWATCHES[3];
const BLOCK_SEAM: [(f32, f32); 4] = [(0.095, 1.49), (0., 1.31), (0., 0.99), (0.18, 0.99)];

#[cfg(test)]
mod texture_tests;

pub(crate) mod outfit;

/// 一次选择同一截面上的全部三角形，关节保留一圈真实的边，供后续蒙皮弯曲。
enum Step {
    Cut(Vec3, f32),
    Extrude(usize, f32, f32),
    Legs(f32, f32),
}

fn change_ring(
    document: &mut GlbStructure, id: usize, mesh: usize, select: &dyn Fn(Vec3) -> bool,
    scale: Vec3, offset: Vec3,
) -> Result<(), String> {
    let (points, indices) = document.primitive_geometry(id, 0)?;
    let mut positions = points.clone();
    let mut affected = Vec::new();
    for (i, p) in positions.iter_mut().enumerate() {
        if select(*p) {
            *p = scale * *p + offset;
            affected.push(i as u32);
        }
    }
    if affected.is_empty() { return Err("未选中目标顶点环".into()); }
    document.replace_mesh_positions_transformed(id, mesh, &[PrimitivePositionEdit {
        primitive: 0, expected_positions: &points, expected_indices: &indices, positions: &positions,
    }], &[PrimitivePositionTransform {
        primitive: 0, local_linear: Mat3::from_diagonal(scale), affected: &affected, mirrored: &[], weighted: &[],
    }])?;
    Ok(())
}

fn model(ops: &MeshOperations, document: &mut GlbStructure) -> Result<(), String> {
    let parent = document.ensure_scene_zero()?;
    if !document.children(parent)?.is_empty() { return Err("只能从空 GLB 开始制作人物".into()); }
    source_glbs::append_primitive(document, parent, tree_shape_target(false)?, Vec3::ZERO)?;
    let node = document.children(parent)?.into_iter().find(|n| n.mesh.is_some()).ok_or("未创建立方体")?;
    let mesh = node.mesh.ok_or("立方体网格缺失")?;
    let id = node.index;
    let change = |document: &mut GlbStructure, select: &dyn Fn(Vec3) -> bool, scale, offset| {
        change_ring(document, id, mesh, select, scale, offset)
    };
    // 从立方体缩放成躯干。底面留出双腿间隙，横切肩线后两侧各选一个连续面区。
    let (cube, _) = document.primitive_geometry(id, 0)?;
    let min = cube.iter().copied().reduce(Vec3::min).ok_or("立方体缺少顶点")?;
    let max = cube.iter().copied().reduce(Vec3::max).unwrap();
    let scale = Vec3::new(0.38, 0.64, 0.21) / (max - min);
    change(document, &|_| true, scale, Vec3::Y * 1.18 - (min + max) * 0.5 * scale)?;
    use Step::*;
    for (step, operation) in [
        Cut(Vec3::X, -0.026), Cut(Vec3::X, 0.026), Cut(Vec3::Y, 1.36),
        Legs(0.86, 0.40), Legs(0.46, 0.35), Legs(0.11, 0.11),
        Extrude(0, 0.19, 0.29), Extrude(0, 0.48, 0.27), Extrude(0, 0.75, 0.14),
        Extrude(1, 1.50, 0.045), Extrude(1, 1.545, 0.05), Extrude(1, 1.595, 0.20),
        Extrude(1, 1.795, 0.025),
    ].into_iter().enumerate() {
        let parts = [document.primitive_geometry(id, 0)?];
        let work = native_edit_mesh(&parts, None, Mat4::IDENTITY, Default::default())?;
        let result = match operation {
            Cut(axis, offset) => (ops.topology.knife)(&parts, &work, Mat4::IDENTITY, axis * offset, axis, None, &Default::default()),
            Extrude(_, _, distance) | Legs(_, distance) => {
                let selected: MeshSelection = work.source_faces().iter().enumerate()
                    .filter_map(|(i, face)| {
                        let points = face.corners.map(|corner| parts[0].0[corner]);
                        let on_cap = points.iter().all(|p| match operation {
                            Extrude(0, x, _) => (p.x.abs() - x).abs() < 0.0001 && p.y >= 1.3599,
                            // 手臂顶面也在肩高，向上挤脖子时只取躯干内侧。
                            Extrude(_, y, _) => (p.y - y).abs() < 0.0001 && p.x.abs() <= 0.1901,
                            Legs(y, _) => (p.y - y).abs() < 0.0001 && p.x.abs() >= 0.0259,
                            Cut(..) => false,
                        });
                        (on_cap && (!matches!(operation, Legs(..)) || points.iter().all(|p| p.x.signum() == points[0].x.signum()))).then_some(i)
                    }).collect();
                if selected.len() < 2 { return Err(format!("第 {step} 步未选中完整截面")); }
                (ops.topology.extrude)(&parts, &work, Mat4::IDENTITY, &selected, distance, None, &Default::default())
            }
        }.map_err(|e| format!("第 {step} 步建模失败，{e}"))?.ok_or("拓扑操作无变化")?;
        let part = &result.primitives[0];
        document.replace_mesh_topology(id, mesh, &[PrimitiveTopologyEdit {
            primitive: 0, expected_positions: &parts[0].0, expected_indices: &parts[0].1,
            vertices: &part.vertices, positions: &part.positions, indices: &part.indices,
        }])?;
    }
    // 按顶点环收踝、袖口、脖颈和头顶。重复的面角始终使用同一个局部变换。
    for (lower, upper, width) in [(1.54, 1.56, 0.36), (1.56, 1.8, 0.69), (1.8, 1.83, 0.56)] {
        change(document, &|p| p.y > lower && p.y <= upper, Vec3::new(width, 1., width * 1.56), Vec3::ZERO)?;
    }
    for side in [-1., 1.] {
        change(document, &|p| p.y < 0.12 && p.x * side > 0., Vec3::new(0.84, 1., 1.), Vec3::X * side * 0.02128)?;
    }
    change(document, &|p| p.y < 0.12 && p.z > 0., Vec3::ONE, Vec3::Z * 0.095)?;
    for (lower, upper, depth) in [(0.2, 0.74, 0.67), (0.74, 0.9, 0.44)] {
        change(document, &|p| p.x.abs() > lower && p.x.abs() <= upper,
            Vec3::new(1., 0.84, depth), Vec3::Y * (1.43 * 0.16))?;
    }

    let faces = |doc: &GlbStructure, pick: &dyn Fn(Vec3) -> bool| -> Result<Vec<(usize, usize)>, String> {
        let (points, indices) = doc.primitive_geometry(id, 0)?;
        Ok(indices.chunks_exact(3).enumerate().filter_map(|(i, tri)| {
            let center = tri.iter().map(|&v| points[v as usize]).sum::<Vec3>() / 3.;
            pick(center).then_some((0, i))
        }).collect())
    };
    let all = faces(document, &|_| true)?;
    document.edit_mesh_surface(id, mesh, &all, MeshSurfaceEdit::Unwrap)?;
    let tunic = faces(document, &|p| (0.86..=1.515).contains(&p.y) && p.x.abs() < 0.751)?;
    document.edit_mesh_surface(id, mesh, &tunic, MeshSurfaceEdit::Transform {
        offset: Vec2::new(0.015, 0.01), angle: 0.08, scale: 0.88,
    })?;
    document.edit_mesh_surface(id, mesh, &tunic, fabric()?)?;
    let skin = faces(document, &|p| p.y > 1.515 || p.x.abs() > 0.751)?;
    document.edit_mesh_surface(id, mesh, &skin, MeshSurfaceEdit::Create {
        color: [0.94, 0.52, 0.29, 1.], image: None,
    })?;
    let pants = faces(document, &|_| true)?;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    document.edit_mesh_surface(id, mesh, &pants, (ops.surface.bake)(&super::material_nodes::Graph::trousers()?, &cancel)?)?;
    // 在衣襟上画一对金线。按建模视口投射真实三维笔触，校验分材质后仍使用原始面角。
    let (stroke, picked) = shirt(document, id, mesh, BLOCK_SEAM)?;
    if !(ops.surface.paint)(&stroke, document, &picked, &cancel)? || (ops.surface.sample)(&stroke, document, &picked, &cancel)? != THREAD {
        return Err("角色衣襟未写入画笔颜色".into());
    }
    Ok(())
}

fn fabric() -> Result<MeshSurfaceEdit, String> {
    let pattern = image::RgbImage::from_fn(SHIRT_EDGE, SHIRT_EDGE, |x, y| image::Rgb(if (x + y) % 16 < 2 {
        [44, 162, 160]
    } else { [15, 133, 145] }));
    image_material(pattern)
}

fn image_material(pattern: image::RgbImage) -> Result<MeshSurfaceEdit, String> {
    let mut png = Cursor::new(Vec::new());
    pattern.write_to(&mut png, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(MeshSurfaceEdit::Create {
        color: [1.;4], image: Some(Arc::from(png.into_inner())),
    })
}

fn editable(doc: &GlbStructure, id: usize) -> Result<WorldMesh, String> {
    let (_, parts, _, editing) = source_glbs::read_editable_geometry(doc, id, &std::sync::atomic::AtomicBool::new(false))?;
    if editing.stale { return Err("角色编辑后多边面映射失效".into()); }
    native_edit_mesh(&parts, None, Mat4::IDENTITY, editing)
}

/// 以工作台视口的投影落笔，实际命中面、纹素半径和镜像均走原画笔。
fn brush(
    id: usize, mesh: usize, eye: Vec3, path: &[(f32, f32)], color: [u8; 3], radius: f32,
) -> Result<Stroke, String> {
    let camera = crate::viewport::placement_move::MoveCamera::from_projection(
        &Projection::Perspective(PerspectiveProjection::default()),
        &GlobalTransform::from(Transform::from_translation(eye)), Vec2::splat(512.), 1.,
    ).ok_or("角色画布相机无效")?;
    let points = path.iter().map(|&(x, y)| camera.project(Vec3::new(x, y, 0.105)))
        .collect::<Option<Vec<_>>>().ok_or("画笔超出角色视口")?;
    Ok(Stroke { camera, points, node: id, expected: mesh,
        radius, color, mode: super::PaintAction::Brush, mirror: Some(Mat4::IDENTITY) })
}

fn shirt(document: &GlbStructure, id: usize, mesh: usize, seam: [(f32, f32); 4])
    -> Result<(Stroke, WorldMesh), String>
{
    let stroke = brush(id, mesh, Vec3::new(0., 1.25, 2.5), &seam, THREAD, 3.)?;
    Ok((stroke, editable(document, id)?))
}

pub(crate) fn author(path: &Path, ops: &MeshOperations) -> Result<(), String> {
    let empty = AnimationDocument::load(path)?;
    let model = empty.edit_structure(|doc| model(ops, doc))?;
    model.save_rebased(path)?;
    verify(path, false).map(|_| ())
}

/// 独立读取标准 GLB，检查纹理、材质分区与每个面的 UV 一直保留到调权和动画落盘后。
pub(crate) fn verify(path: &Path, skinned: bool) -> Result<serde_json::Value, String> {
    verify_surface(path, skinned, 3)
}

fn verify_surface(path: &Path, skinned: bool, material_count: usize) -> Result<serde_json::Value, String> {
    let model = bevy::gltf::gltf::Gltf::open(path).map_err(|e| e.to_string())?;
    let mut triangles = 0;
    let mut materials = std::collections::BTreeSet::new();
    let mut textured = false;
    let mut painted = 0;
    for part in model.meshes().flat_map(|mesh| mesh.primitives()) {
        let read = part.reader(|_| model.blob.as_deref());
        let vertices = read.read_positions().ok_or("角色缺少坐标")?.count();
        let uv = read.read_tex_coords(0).ok_or("角色缺少 UV")?.into_f32();
        if uv.len() != vertices || !uv.into_iter().flatten().all(f32::is_finite) {
            return Err("角色 UV 数量或浮点值无效".into());
        }
        if skinned && (read.read_joints(0).is_none() || read.read_weights(0).is_none()) {
            return Err("个别图元在保存时丢失蒙皮".into());
        }
        triangles += read.read_indices().ok_or("角色缺少索引")?.into_u32().len() / 3;
        materials.insert(part.material().index());
        if let Some(info) = part.material().pbr_metallic_roughness().base_color_texture() {
            if let bevy::gltf::gltf::image::Source::View {view, ..} = info.texture().source().source() {
                let data = model.blob.as_ref().ok_or("缺少贴图数据")?;
                let png = data.get(view.offset()..view.offset()+view.length()).ok_or("基础色贴图越界")?;
                let surface = image::load_from_memory(png).map_err(|e| e.to_string())?.into_rgb8();
                if surface.dimensions() == (SHIRT_EDGE, SHIRT_EDGE) {
                    textured |= surface.pixels().any(|p| p.0 == [15, 133, 145]);
                    painted += surface.pixels().filter(|p| p.0 == THREAD).count();
                }
            }
        }
    }
    let clips = model.animations().filter_map(|clip| clip.name()).collect::<Vec<_>>();
    // 同时检查被网格真实引用的作者配方和两张运行时图，防止绑骨后只留下未使用的材质槽。
    let document = AnimationDocument::load(path)?;
    let expected = serde_json::to_value(super::material_nodes::Graph::trousers()?).map_err(|e| e.to_string())?;
    let slot = materials.iter().flatten().find(|&&id| document.material_nodes(id) == Some(&expected))
        .ok_or("角色长裤缺少可编辑的节点配方")?;
    let pbr = model.materials().nth(*slot).ok_or("节点材质槽无效")?.pbr_metallic_roughness();
    for info in [pbr.base_color_texture(), pbr.metallic_roughness_texture()] {
        let texture = info.ok_or("缺少节点烘焙贴图")?.texture();
        let bevy::gltf::gltf::image::Source::View { view, .. } = texture.source().source() else {
            return Err("节点材质未内嵌".into());
        };
        let png = model.blob.as_ref().and_then(|blob| blob.get(view.offset()..view.offset()+view.length()))
            .ok_or("节点贴图数据越界")?;
        let image = image::load_from_memory(png).map_err(|e| e.to_string())?;
        if image.width() != 512 || image.height() != 512 { return Err("节点烘焙尺寸错误".into()); }
    }
    if triangles <= 12 || materials.len() != material_count || !textured || skinned != model.skins().next().is_some()
        || (skinned && !["Idle","Walk","Run"].iter().all(|clip| clips.contains(clip))) {
        return Err(format!("角色回读失败，{triangles} 三角，材质 {materials:?}，贴图 {textured}，动作 {clips:?}"));
    }
    if painted == 0 { return Err("角色基础色贴图未保留衣襟金线".into()); }
    Ok(serde_json::json!({"triangles":triangles, "materials":materials.len(),"clips":clips,"texture":textured,
        "node_material_slot":slot, "painted_texels":painted}))
}
