//! 专项证据的非阻塞 GPU 截图和自有 GLB 原子替换。

use super::{MOTIONS, STATIC};
use super::workflow_validation::{self, AnimationProbe};
use bevy::{
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured},
    tasks::IoTaskPool,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Cursor, Read, Write},
    path::Path,
    sync::{Mutex, mpsc},
};

pub(crate) type CaptureTask = Mutex<mpsc::Receiver<Result<Option<Value>, String>>>;

#[derive(Clone, Copy)]
pub(crate) enum Region {
    Help(URect), Statistics(URect), Button { glyphs: URect, interior: URect },
    Uv(URect), NodePreview(URect), Weapons(URect), Renamed(URect),
    // 取投影到实际画布的图元内部。材质、光照各异，夹具只提供预期的色彩关系。
    Material(URect, fn(u8, u8, u8) -> bool),
}

pub(crate) fn capture(
    world: &mut World,
    pending: &mut Option<CaptureTask>,
    path: &Path,
    checks: impl IntoIterator<Item = Region>,
) -> Result<Option<Value>, String> {
    if let Some(receiver) = pending {
        return match receiver.get_mut().map_err(|error| error.to_string())?.try_recv() {
            Ok(result) => { *pending = None; result }
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err("窗口截图没有返回 GPU 回执".into()),
        };
    }
    let (sender, receiver) = mpsc::sync_channel(1);
    *pending = Some(Mutex::new(receiver));
    let path = path.to_owned();
    let checks: Vec<_> = checks.into_iter().collect();
    world.spawn(Screenshot::primary_window()).observe(move |event: On<ScreenshotCaptured>| {
        let (image, path, sender) = (event.image.clone(), path.clone(), sender.clone());
        let checks = checks.clone();
        IoTaskPool::get().spawn(async move {
            let result = (|| {
                let image = image.try_into_dynamic().map_err(|error| error.to_string())?.to_rgba8();
                let (width, height) = image.dimensions();
                if width < 320 || height < 240 {
                    return Err("GPU 截图没有实际编辑器窗口尺寸".into());
                }
                let clear = image.get_pixel(0, 0);
                let varied = (0..height).step_by(13).flat_map(|y| (0..width).step_by(13).map(move |x| (x, y)))
                    .filter(|&(x, y)| image.get_pixel(x, y) != clear).take(64).count();
                if varied < 64 { return Ok(None); } // 若窗口只交付了清屏帧，下一轮重新请求回读。
                let mut proof = json!({"source":"Bevy ScreenshotCaptured","width":width,"height":height});
                let mut others = Vec::new();
                // 所有区域必须来自同一帧。带贴图和纯色的渲染管线可能在不同帧就绪。
                for check in checks {
                    let (region, key, background) = match check {
                        Region::Help(rect) => (rect, "help_text_pixels", 70),
                        Region::Statistics(rect) => (rect, "statistics_text_pixels", 70),
                        Region::Button { glyphs, interior } => {
                            // 截图尺寸可能在排版和 GPU 回读之间变化，须核对完整字形和按钮内框。
                            if glyphs.min.cmpge(glyphs.max).any() || glyphs.min.cmplt(interior.min).any()
                                || glyphs.max.cmpgt(interior.max).any() || interior.max.cmpgt(UVec2::new(width, height)).any() {
                                return Err(format!("动画副本字形 {glyphs:?} 或按钮内框 {interior:?} 不完整，截图 {width}×{height}"));
                            }
                            proof["bounds_px"] = json!([glyphs.min.to_array(), glyphs.max.to_array()]);
                            proof["interior_px"] = json!([interior.min.to_array(), interior.max.to_array()]);
                            (interior, "button_text_pixels", 70)
                        }
                        Region::Uv(rect) => (rect, "uv_selected_pixels", 100),
                        Region::NodePreview(rect) => (rect, "node_gold_pixels", 100),
                        Region::Weapons(rect) => (rect, "weapon_cyan_pixels", 0),
                        Region::Renamed(rect) => {
                            // 取画布中部，排除边角的绿色坐标轴和工具栏。
                            let pad = rect.size() / 4;
                            (URect::from_corners(rect.min + pad, rect.max - pad), "skin_green_pixels", 0)
                        }
                        Region::Material(rect, _) => (rect, "material_pixels", 0),
                    };
                    let max = region.max.min(UVec2::new(width, height));
                    if region.min.cmpge(max).any() { return Ok(None); }
                    let mut light = 0;
                    let mut dark = 0;
                    // 检查控件实际矩形，节点预览还应显示夹具的蓝灰底和金色渐变，排除重载过渡帧。
                    for y in region.min.y..max.y {
                        for x in region.min.x..max.x {
                            let [r, g, b, _] = image.get_pixel(x, y).0;
                            let brightest = r.max(g).max(b);
                            let dimmest = r.min(g).min(b);
                            light += u32::from(match check {
                                // 汉字笔画可能占字形框的大半。暗底按完整按钮内框计，亮字只能来自实际字形范围。
                                Region::Button { glyphs, .. } if !(glyphs.min.x..glyphs.max.x).contains(&x)
                                    || !(glyphs.min.y..glyphs.max.y).contains(&y) => false,
                                Region::Help(_) | Region::Statistics(_) | Region::Button { .. } => dimmest > 100 && brightest - dimmest < 32,
                                Region::Uv(_) => r > 160 && g > 100 && r.saturating_sub(g) > 20 && g.saturating_sub(b) > 20,
                                Region::NodePreview(_) => r > 160 && r > g && g > b && b > 35,
                                Region::Renamed(_) => g > 125 && g.saturating_sub(r) > 38 && g.saturating_sub(b) > 45,
                                // 夹具的青钢贴图在中性网格上呈青色，排除角落的深蓝坐标轴。
                                Region::Weapons(_) => g > 120 && b > g && g.saturating_sub(r) > 55 && b - g < 45,
                                Region::Material(_, expected) => expected(r, g, b),
                            });
                            dark += u32::from(brightest < background);
                        }
                    }
                    if light < 32 || background != 0 && dark * 2 < (max.x - region.min.x) * (max.y - region.min.y) {
                        return Ok(None); // UI 重挂的首个回读允许尚未绘制正文，下一帧再取。
                    }
                    // GPU 回执可能晚到几帧，保留送检矩形供父进程对照排版。
                    if let Region::Statistics(rect) = check {
                        proof["last_line_px"] = json!([rect.min.to_array(), rect.max.to_array()]);
                    }
                    if let Region::Material(rect, _) = check {
                        let sample = json!([rect.min.to_array(), rect.max.to_array()]);
                        if proof.get(key).is_some() {
                            others.push(json!({"sample_px":sample,"material_pixels":light}));
                            continue;
                        }
                        proof["sample_px"] = sample;
                    }
                    proof[key] = json!(light);
                }
                if !others.is_empty() { proof["other_primitives"] = Value::Array(others); }
                let mut output = Cursor::new(Vec::new());
                image::DynamicImage::ImageRgba8(image).write_to(&mut output, image::ImageFormat::Png)
                    .map_err(|error| error.to_string())?;
                let bytes = output.into_inner();
                write_new(&path, &bytes)?;
                proof["sha256"] = json!(sha256(&bytes));
                Ok(Some(proof))
            })();
            let _ = sender.send(result);
        }).detach();
    });
    Ok(None)
}

pub(super) fn replace_clip_file(work: &Path, assets: &Path, original: &[u8]) -> Result<(), String> {
    let project = work.join("project");
    let target = assets.join(MOTIONS);
    let replacement = assets.join(STATIC);
    // 只允许在本轮拥有的真实工程替换原文件，若输入、目录或归属发生变化就保留现场。
    for path in [work, &project, assets, &target, &replacement] {
        if path.canonicalize().ok().as_deref() != Some(path) {
            return Err(format!("拒绝替换越界的验收夹具：{}", path.display()));
        }
    }
    let owner: Value = serde_json::from_slice(&read_small(&work.join(".project-browser-owner.json"))?)
        .map_err(|error| error.to_string())?;
    if assets != project.join("assets")
        || owner["purpose"] != "owned-project-browser-validation"
        || owner["project"] != json!(project)
        || owner["work"] != json!(work)
        || read_small(&target)? != original
    {
        return Err("验收 GLB 原始字节或工程归属已变化，拒绝替换".into());
    }
    let staged = work.join("motion-replacement.part");
    write_new(&staged, &read_small(&replacement)?)?;
    if read_small(&target)? != original {
        return Err("待替换验收 GLB 在准备期间发生变化".into());
    }
    fs::rename(&staged, &target).map_err(|error| format!("自有动作 GLB 原子替换失败：{error}"))
}

/// 将业务保存刚落盘的原源文件留作父进程证据，后续目录热替换仍用同一份字节保护。
pub(super) fn saved_clip_file(
    work: &Path, assets: &Path, original: &[u8], expected: AnimationProbe,
) -> Result<(Vec<u8>, Value), String> {
    let source = assets.join(MOTIONS);
    if assets != work.join("project/assets") || source.canonicalize().ok().as_deref() != Some(source.as_path()) {
        return Err("动画保存回读已离开本轮自有工程".into());
    }
    let bytes = read_small(&source)?;
    let disk_key = workflow_validation::read_saved(&source, expected.key_identity)?;
    if bytes == original || disk_key != json!(expected.key) || read_small(&source)? != bytes {
        return Err("工程动画保存后的实际字节或关键帧与编辑回执不符".into());
    }
    write_new(&work.join("edited-motion.glb"), &bytes)?;
    let proof = json!({
        "source":MOTIONS,"source_before_sha256":sha256(original),"source_after_sha256":sha256(&bytes),
        "key_identity":expected.key_identity,"disk_key":disk_key,"save_receipt":expected.save_receipt,
    });
    Ok((bytes, proof))
}

pub(super) fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn read_small(path: &Path) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    File::open(path).and_then(|file| file.take(64 * 1024 + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("无法读取自有夹具 {}：{error}", path.display()))?;
    if bytes.len() > 64 * 1024 { return Err("自有验收数据超出夹具预算".into()); }
    Ok(bytes)
}

pub(super) fn report(path: &Path, value: &Value) -> Result<(), String> {
    write_new(path, &serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?)
}

pub(super) fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    OpenOptions::new().write(true).create_new(true).open(path)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(|error| format!("无法独占写入验收证据 {}：{error}", path.display()))
}
