//! 为临时预览嵌入冻结的外链缓冲和真实图片，保留作者文件原来的资源引用。

use super::{GlbStructure, list};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;

impl GlbStructure {
    /// 只改临时副本的 URI；所有数据来自已冻结快照，不访问磁盘且不改变作者源文件。
    pub(in crate::data) fn embed_external_preview(&mut self, snapshot: &crate::data::GlbExternalSnapshot) -> Result<(), String> {
        let mut buffers = Vec::new();
        for (index, buffer) in list(&self.json, "buffers")?.iter().enumerate() {
            let Some(uri) = buffer.get("uri") else { continue; };
            let uri = uri.as_str().ok_or("GLB 缓冲 URI 无效")?;
            let bytes = if uri.starts_with("data:") {
                if !uri.contains('%') { continue; }
                self.buffers.get(index).and_then(Option::as_deref).ok_or("GLB 缓冲尚未冻结")?
            } else { snapshot.resource(uri)? };
            buffers.push((index, format!("data:application/octet-stream;base64,{}", STANDARD.encode(bytes))));
        }
        let mut images = Vec::new();
        for (index, image) in list(&self.json, "images")?.iter().enumerate() {
            let Some(uri) = image.get("uri") else { continue; };
            let uri = uri.as_str().ok_or("GLB 图片 URI 无效")?;
            if uri.starts_with("data:") {
                if uri.contains('%') { images.push((index, normalize_image_data_uri(uri)?)); }
                continue;
            }
            if image.get("bufferView").is_some() { return Err("GLB 图片来源不明确".into()); }
            let bytes = snapshot.resource(uri)?;
            let mime = match image.get("mimeType") {
                Some(mime) => mime.as_str().filter(|mime| mime.starts_with("image/"))
                    .ok_or("GLB 图片媒体类型无效")?,
                None => crate::data::external::image_mime(uri, bytes).ok_or("无法识别外部图片类型，不能构造预览")?,
            };
            images.push((index, format!("data:{mime};base64,{}", STANDARD.encode(bytes))));
        }
        for (index, uri) in buffers { self.json["buffers"][index]["uri"] = Value::String(uri); }
        for (index, uri) in images { self.json["images"][index]["uri"] = Value::String(uri); }
        Ok(())
    }

}

/// 仅转换显示副本；原 URI 和图片字节仍留在作者文档中。
fn normalize_image_data_uri(uri: &str) -> Result<String, String> {
    let (mime, bytes) = image_data_uri(uri)?;
    Ok(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}

pub(super) fn image_data_uri(uri: &str) -> Result<(String, Vec<u8>), String> {
    let (header, payload) = uri.strip_prefix("data:").and_then(|data| data.split_once(','))
        .ok_or("图片 data URI 缺少数据分隔符")?;
    let header = crate::data::reader::decode_buffer_uri(header)?;
    let header = std::str::from_utf8(&header).map_err(|_| "图片 data URI 的类型不是 UTF-8")?;
    let (mime, encoded) = header.strip_suffix(";base64").map_or((header, false), |mime| (mime, true));
    if !mime.starts_with("image/") { return Err("图片 data URI 的媒体类型无效".into()); }
    let payload = crate::data::reader::decode_buffer_uri(payload)?;
    let bytes = if encoded {
        STANDARD.decode(payload).map_err(|error| format!("图片 data URI 的 base64 无效：{error}"))?
    } else { payload };
    Ok((mime.to_owned(), bytes))
}
