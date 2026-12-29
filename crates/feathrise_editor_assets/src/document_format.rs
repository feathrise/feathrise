//! 资产浏览、缩略图与预览共用文件分类和文本格式白名单，不能按内容猜测并开放任意文件编辑。

use std::path::Path;

/// 文本预览只接受显式白名单；二进制数据和GLTF仍走各自的专用入口。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentFormat {
    Markdown,
    Text,
    Code,
    Config,
}

impl DocumentFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::Markdown => "文档",
            Self::Text => "文本",
            Self::Code => "代码",
            Self::Config => "配置",
        }
    }
}

pub fn document_format(path: &str) -> Option<DocumentFormat> {
    let path = Path::new(path);
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    // 常见无扩展名说明与配置也可查看；模型、图片、字体等格式不会被文本入口抢占。
    match name.as_str() {
        "readme" | "license" | "licence" | "notice" => return Some(DocumentFormat::Text),
        ".env" | ".gitignore" | ".gitattributes" | ".editorconfig" => {
            return Some(DocumentFormat::Config);
        }
        "makefile" | "dockerfile" => return Some(DocumentFormat::Code),
        _ => (),
    }
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "md" | "markdown" => DocumentFormat::Markdown,
        "txt" | "text" | "log" | "csv" | "tsv" => DocumentFormat::Text,
        "json" | "json5" | "ron" | "toml" | "yaml" | "yml" | "ini" | "cfg" | "conf" | "config"
        | "env" | "xml" | "mtl" | "yarnproject" => DocumentFormat::Config,
        "rs" | "py" | "lua" | "js" | "ts" | "jsx" | "tsx" | "mjs" | "cjs" | "c" | "cpp" | "cc"
        | "cxx" | "h" | "hpp" | "cs" | "java" | "go" | "sh" | "ps1" | "bat" | "cmd" | "html"
        | "htm" | "css" | "scss" | "wgsl" | "wesl" | "glsl" | "hlsl" | "vert" | "frag" | "geom" | "comp"
        | "tesc" | "tese" | "metal" | "yarn" | "bsn" => DocumentFormat::Code,
        _ => return None,
    })
}

/// 文件扩展名决定的可视预览方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetPreviewFileKind {
    Image,       // 常见二维纹理；解码后还会复验是否为平面视图。
    Model,       // GLB或GLTF的Scene0。
    Audio,       // 白名单音频只用于试听，不进入场景摆放协议。
    Document,    // 白名单UTF-8文档、源码与配置，支持分页预览和显式编辑。
    Data,        // 二进制作者数据仅显示格式说明，不把内容误作图像或文字。
    Unsupported, // 其他当前没有专用预览器的文件。
}

/// 图片与模型优先使用专用预览；其余文件按共享文本白名单决定入口。
pub fn preview_file_kind(path: &str) -> AssetPreviewFileKind {
    let extension = path
        .rsplit_once('.')
        .map(|(_, extension)| extension)
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "png" | "jpg" | "jpeg" | "ktx2" => AssetPreviewFileKind::Image,
        "glb" | "gltf" => AssetPreviewFileKind::Model,
        "ogg" | "wav" | "mp3" | "flac" => AssetPreviewFileKind::Audio,
        _ if document_format(path).is_some() => AssetPreviewFileKind::Document,
        "r16" | "bin" => AssetPreviewFileKind::Data,
        _ => AssetPreviewFileKind::Unsupported,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_kind_keeps_specialized_formats_and_uses_the_document_whitelist() {
        use AssetPreviewFileKind::*;
        for (path, expected) in [
            ("纹理/墙面.KTX2", Image),
            ("角色/动作.GLB", Model),
            ("目录.gltf/角色.gLtF", Model),
            ("声音/脚步.FlAc", Audio),
            ("说明/README", Document),
            ("脚本/角色.RS", Document),
            ("说明.md.bin", Data),
            ("纹理/地形.R16", Data),
            ("目录.glb/unknown", Unsupported),
            ("文档.md.exe", Unsupported),
        ] {
            assert_eq!(preview_file_kind(path), expected, "{path}");
        }
    }

    #[test]
    fn asset_document_formats_accept_common_sources_configs_and_named_text_files() {
        for (path, expected) in [
            ("文档/说明.MarkDown", DocumentFormat::Markdown),
            ("data/table.TSV", DocumentFormat::Text),
            ("folder.with.dot/README", DocumentFormat::Text),
            ("licenses/LICENSE", DocumentFormat::Text),
            ("settings/config.JSON5", DocumentFormat::Config),
            ("settings/default.RON", DocumentFormat::Config),
            ("settings/test.yml", DocumentFormat::Config),
            ("dialogue/game.yarnproject", DocumentFormat::Config),
            ("settings/.env", DocumentFormat::Config),
            ("settings/.gitignore", DocumentFormat::Config),
            ("shaders/test.WGSL", DocumentFormat::Code),
            ("shaders/test.frag", DocumentFormat::Code),
            ("scripts/init.PS1", DocumentFormat::Code),
            ("scripts/ui.TSX", DocumentFormat::Code),
            ("dialogue/test.yarn", DocumentFormat::Code),
            ("page/index.html", DocumentFormat::Code),
            ("build/Makefile", DocumentFormat::Code),
        ] {
            assert_eq!(document_format(path), Some(expected), "{path}");
        }
    }

    #[test]
    fn asset_document_formats_do_not_reinterpret_binary_or_special_preview_files() {
        for path in [
            "模型.GLTF",
            "模型.glb",
            "图片.png",
            "纹理.ktx2",
            "高度.r16",
            "数据.bin",
            "程序.exe",
            "字体.ttf",
            "音乐.ogg",
            "文档.pdf",
            "notes.md.png",
            "script.rs.bin",
            "unknown.asset",
            "readme.png",
            "folder.rs/unknown",
        ] {
            assert_eq!(document_format(path), None, "{path}");
        }
    }
}
