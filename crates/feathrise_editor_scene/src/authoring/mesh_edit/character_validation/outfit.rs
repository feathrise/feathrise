//! 在面板生成的 A 姿势角色上执行正式网格、材质和纹理操作。只由验收后台任务调用。
use super::*;
use super::super::{MeshElementKind, material_nodes::Graph};
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;

// 面部 UV 沿中线分成两岛。用镜像画笔跨图元的真实投影落笔，避免直接向贴图写固定坐标。
fn portrait(ops: &MeshOperations, doc: &mut GlbStructure, id: usize, mesh: usize, picked: &WorldMesh, cancel: &AtomicBool) -> Result<(), String> {
    let ink = [36, 26, 32];
    let strokes: &[(&[(f32, f32)], [u8; 3], f32)] = &[
        (&[(0.015, 1.696), (0.035, 1.703), (0.050, 1.701)], ink, 5.5),
        (&[(0.017, 1.678), (0.032, 1.680), (0.046, 1.680)], [255, 241, 215], 9.),
        (&[(0.031, 1.677), (0.031, 1.682)], ink, 9.),
        (&[(0.017, 1.681), (0.033, 1.685), (0.050, 1.684)], ink, 4.),
        (&[(0.029, 1.681)], [255, 244, 213], 2.5),
        (&[(0.008, 1.645), (0.012, 1.645)], [142, 77, 56], 3.),
        (&[(0., 1.624), (0.012, 1.624), (0.020, 1.627)], [127, 48, 41], 3.5),
    ];
    for &(points, color, radius) in strokes {
        let stroke = brush(id, mesh, Vec3::new(0., 1.675, 0.45), points, color, radius)?;
        if !(ops.surface.paint)(&stroke, doc, picked, cancel)? || (ops.surface.sample)(&stroke, doc, picked, cancel)? != color {
            return Err(format!("角色面部绘制未生效，起笔位置 {:?}", points[0]));
        }
    }
    Ok(())
}

fn body(source: &AnimationDocument) -> Result<usize, String> {
    gltf::Gltf::from_slice(source.disk_bytes()).map_err(|e| e.to_string())?
        .nodes().find(|n| n.mesh().is_some() && n.skin().is_some())
        .map(|n| n.index()).ok_or_else(|| "试装角色缺少蒙皮网格".into())
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Region { Hair, Skin, Sash, Boots, Trim, Coat, Pants }

fn region(p: Vec3) -> Region {
    use Region::*;
    // 按 A 姿势的手臂轴向距离区分袖口和手掌，避免用水平切面把手腕分成两色。
    let angle = 38_f32.to_radians();
    let arm = (p.x.abs() - 0.215) * angle.cos() + (1.482 - p.y) * angle.sin();
    if p.y > 1.745 || (p.y > 1.605 && p.z < 0.) { Hair }
    else if p.y > 1.552 || (p.x.abs() > 0.40 && arm > 0.569) { Skin }
    else if p.x.abs() > 0.40 && arm > 0.54 || p.y > 1.535 { Trim }
    else if p.y > 1.09 || p.x.abs() > 0.30 { Coat }
    else if p.y > 0.99 { Sash }
    else if p.y < 0.31 { Boots }
    else { Pants }
}

fn select(doc: &GlbStructure, id: usize, target: Region) -> Result<Vec<(usize,usize)>, String> {
    // 每次拆分重建源角映射。一次选整张编辑面，跨材质后不沿用旧图元内的三角序号。
    let world = editable(doc, id)?;
    let mut faces = Vec::new();
    for i in 0..world.faces().len() {
        if region(world.center(MeshElementKind::Face, i)) == target {
            faces.extend(world.face_sources(i).ok_or("服装选面缺少来源")?.iter().map(|f| (f.primitive, f.triangle)));
        }
    }
    Ok(faces)
}

pub(crate) fn author(path: &Path, ops: &MeshOperations) -> Result<AnimationDocument, String> {
    let source = AnimationDocument::load(path)?;
    let id = body(&source)?;
    let draft = source.edit_structure(|doc| {
        let cancel = AtomicBool::new(false);
        let (mesh, parts, _, editing) = source_glbs::read_editable_geometry(doc, id, &cancel)?;
        if parts.len() != 1 { return Err("试装需要本轮创建的单图元人形".into()); }
        let world = native_edit_mesh(&parts, None, Mat4::IDENTITY, editing)?;
        let (counts, joined) = (ops.topology.join)(&world, &parts, &MeshSelection::all(world.faces().len()), 15, &cancel)?;
        let quads = counts.quads;
        let joined = joined.ok_or("角色没有可合并的三角面")?;
        if quads == 0 || joined.primitives[0].indices != parts[0].1
            || !doc.set_edit_faces(id, &joined.primitives[0].faces)? {
            return Err("合并编辑面未保留原有三角化".into());
        }
        // 放宽髋部以下的衣摆、加厚靴筒。保留量腰围的环、脚底接触面和指尖。
        change_ring(doc, id, mesh, &|p| (0.89..0.99).contains(&p.y) && p.x.abs() < 0.25,
            Vec3::new(1.10, 1., 1.10), Vec3::ZERO)?;
        change_ring(doc, id, mesh, &|p| (0.10..0.32).contains(&p.y),
            Vec3::new(1., 1., 1.16), Vec3::ZERO)?;
        let boots = select(doc, id, Region::Boots)?;
        let coat = select(doc, id, Region::Coat)?;
        if !doc.edit_mesh_surface(id, mesh, &boots, MeshSurfaceEdit::Unwrap)?
            || !doc.edit_mesh_surface(id, mesh, &coat, MeshSurfaceEdit::Transform {
                offset: Vec2::new(0.01, 0.01), angle: 0.025, scale: 0.94,
            })? { return Err("服装 UV 未更新".into()); }
        let solid = |color| MeshSurfaceEdit::Create { color, image: None };
        use Region::*;
        for (area, material) in [
            (Coat, fabric()?),
            (Hair, solid([0.012, 0.016, 0.025, 1.])),
            (Skin, image_material(image::RgbImage::from_pixel(1024, 2048, image::Rgb([235, 175, 130])))?),
            (Sash, solid([0.42, 0.026, 0.025, 1.])),
            (Boots, solid([0.05, 0.025, 0.018, 1.])),
            (Trim, solid([0.9, 0.44, 0.065, 1.])),
            (Pants, (ops.surface.bake)(&Graph::trousers()?, &cancel)?),
        ] {
            let faces = select(doc, id, area)?;
            doc.edit_mesh_surface(id, mesh, &faces, material)?;
        }
        let seam = [(0.098, 1.51), (0., 1.34), (0., 1.115), (0.126, 1.115)];
        let (stroke, picked) = shirt(doc, id, mesh, seam)?;
        if !(ops.surface.paint)(&stroke, doc, &picked, &cancel)? || (ops.surface.sample)(&stroke, doc, &picked, &cancel)? != THREAD {
            return Err("上衣的镜像金线未写入命中的实际三角面".into());
        }
        portrait(ops, doc, id, mesh, &picked, &cancel)?;
        if count_quads(&picked) != quads { return Err("改形或更换材质丢失了四边面".into()); }
        Ok(())
    })?;
    draft.save_rebased(path)
}

fn count_quads(world: &WorldMesh) -> usize {
    world.faces().iter().filter(|f| f.indices().len() == 4).count()
}

pub(crate) fn verify(path: &Path) -> Result<Value, String> {
    let mut proof = verify_surface(path, true, 7)?;
    let source = AnimationDocument::load(path)?;
    let doc = GlbStructure::from_bytes(source.disk_bytes())?;
    let world = editable(&doc, body(&source)?)?;
    let quads = count_quads(&world);
    let remaining = world.faces().len() - quads;
    if quads == 0 || proof["triangles"] != quads * 2 + remaining {
        return Err("重开后服装编辑面与渲染三角数不符".into());
    }
    proof["quads"] = json!(quads);
    proof["remaining_triangles"] = json!(remaining);
    Ok(proof)
}
