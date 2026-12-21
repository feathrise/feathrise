//! 文件桌面专项的真实GPU回读；截图落盘与字节摘要在IO池完成，不阻塞作者帧。

use bevy::{
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured},
    tasks::IoTaskPool,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs::OpenOptions, io::{Cursor, Write}, path::Path, sync::{Mutex, mpsc}};

pub type CaptureTask = Mutex<mpsc::Receiver<Result<Option<Value>, String>>>;

pub fn capture(world: &mut World, pending: &mut Option<CaptureTask>, path: &Path) -> Result<Option<Value>, String> {
    capture_field(world,pending,path,None)
}

/// 需要验证原生输入正文时，从同一张 GPU 回读检查实际布局内部的前景像素。
pub fn capture_field(world: &mut World, pending: &mut Option<CaptureTask>, path: &Path, field: Option<URect>) -> Result<Option<Value>, String> {
    if let Some(receiver) = pending {
        return match receiver.get_mut().map_err(|error| error.to_string())?.try_recv() {
            Ok(result) => { *pending = None; result }
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err("文件桌面截图未返回GPU回执".into()),
        };
    }
    let (sender, receiver) = mpsc::sync_channel(1);
    *pending = Some(Mutex::new(receiver));
    let path = path.to_owned();
    world.spawn(Screenshot::primary_window()).observe(move |event: On<ScreenshotCaptured>| {
        let (image, path, sender) = (event.image.clone(), path.clone(), sender.clone());
        IoTaskPool::get().spawn(async move {
            let result = (|| {
                let image = image.try_into_dynamic().map_err(|error| error.to_string())?.to_rgba8();
                let (width, height) = image.dimensions();
                if width < 640 || height < 480 { return Err("文件桌面没有实际工作台截图尺寸".into()); }
                let clear = image.get_pixel(0, 0);
                let varied = (0..height).step_by(13).flat_map(|y| (0..width).step_by(13).map(move |x| (x, y)))
                    .filter(|&(x, y)| image.get_pixel(x, y) != clear).take(64).count();
                if varied < 64 { return Ok(None); }
                let field_pixels=field.map(|r|(r.min.y..r.max.y.min(height)).flat_map(|y|(r.min.x..r.max.x.min(width)).map(move|x|(x,y)))
                    .filter(|&(x,y)|image.get_pixel(x,y).0[..3].iter().any(|&v|v>100)).count());
                let mut output = Cursor::new(Vec::new());
                image::DynamicImage::ImageRgba8(image).write_to(&mut output, image::ImageFormat::Png)
                    .map_err(|error| error.to_string())?;
                let bytes = output.into_inner();
                write_new(&path, &bytes)?;
                if field_pixels.is_some_and(|n|n<24){return Err("原生输入已有字形排版，但截图中的文字区域仍是空白".into());}
                Ok(Some(json!({"source":"Bevy ScreenshotCaptured","width":width,"height":height,
                    "field_foreground_pixels":field_pixels,
                    "sha256":Sha256::digest(&bytes).iter().map(|byte| format!("{byte:02x}")).collect::<String>()})))
            })();
            let _ = sender.send(result);
        }).detach();
    });
    Ok(None)
}

pub fn report(path: &Path, value: &Value) -> Result<(), String> {
    write_new(path, &serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?)
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    OpenOptions::new().write(true).create_new(true).open(path)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(|error| format!("无法独占写入文件桌面证据 {}：{error}", path.display()))
}
