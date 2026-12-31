//! 对比同一台阶顶面在两个视图中的实际像素。只在 Blender 专项的窗口退出后读取 PNG。
use super::{Path, Value, decode_png, digest, fs, json};
use bevy::prelude::{Mat4, Vec2, Vec3};

fn array<const N: usize>(field: &Value) -> Result<[f32; N], String>
where
    [f32; N]: serde::de::DeserializeOwned,
{
    serde_json::from_value(field.clone()).map_err(|e| format!("台阶投影数据缺失或无效：{e}"))
}

pub(super) fn visible_step(
    editor: &Path,
    game: &Path,
    source: &Value,
    observed: &Value,
) -> Result<Value, String> {
    // 夹具只有一个镜像台阶。F12 可见网格的剔除盒应随几何变化，不能继续使用原方块。
    let bounds = &observed["blender_mesh_bounds"];
    let center = Vec3::from_array(array(&source["saved_record"]["translation"])?);
    let half = Vec3::new(2., 0.03125, 1.5);
    if bounds.as_array().map(Vec::len) != Some(1)
        || !Vec3::from_array(array(&bounds[0][0])?).abs_diff_eq(center - half, 0.001)
        || !Vec3::from_array(array(&bounds[0][1])?).abs_diff_eq(center + half, 0.001)
    {
        return Err(format!("F12 实际可见台阶包围盒不符：{bounds}"));
    }

    let probe = &source["top_probe"];
    let world = Vec3::from_array(array(&probe["world"])?);
    let view = &observed["render_readiness"];
    let camera = Mat4::from_cols_array(&array(&view["camera_world"])?);
    let clip = Mat4::from_cols_array(&array(&view["clip_from_view"])?);
    let ndc = (clip * camera.inverse()).project_point3(world);
    if !(0.0..=1.0).contains(&ndc.z) {
        return Err(format!("F12 台阶顶部未进入主视图：{ndc:?}"));
    }
    let size = Vec2::from_array(array(&view["size"])?);
    let pixel = (ndc.truncate() * Vec2::new(0.5, -0.5) + 0.5) * size;
    let author = red_patch(
        &editor.join("blender-roundtrip-feathrise.png"),
        Vec2::from_array(array(&probe["editor"])?),
    )?;
    let runtime = red_patch(&game.join("game.png"), pixel)?;
    Ok(json!({"world":world.to_array(),"editor":author,"game":runtime,"bounds":bounds}))
}

fn red_patch(path: &Path, point: Vec2) -> Result<Value, String> {
    let bytes = fs::read(path).map_err(|e| format!("无法读取台阶截图：{e}"))?;
    let rgb = decode_png(&bytes)?
        .try_into_dynamic()
        .map_err(|e| e.to_string())?
        .to_rgb8();
    let (x, y) = (point.x as u32, point.y as u32);
    if !point.is_finite()
        || x < 2
        || y < 2
        || x.saturating_add(2) >= rgb.width()
        || y.saturating_add(2) >= rgb.height()
    {
        return Err(format!("台阶探针 {point:?} 在截图外：{}", path.display()));
    }
    // 色调映射和光照会改变亮度。只要求 5×5 邻域多数像素呈明显红色，排除灰色清屏轮廓。
    let mut red = 0;
    for row in y - 2..=y + 2 {
        for column in x - 2..=x + 2 {
            let [r, g, b] = rgb.get_pixel(column, row).0;
            red += u32::from(r.saturating_sub(g.max(b)) >= 32);
        }
    }
    let report =
        json!({"pixel":[x,y],"rgb":rgb.get_pixel(x,y).0,"red_of_25":red,"sha256":digest(&bytes)});
    if red <= 12 {
        return Err(format!(
            "台阶顶面未渲染出红色：{}，{report}",
            path.display()
        ));
    }
    Ok(report)
}
