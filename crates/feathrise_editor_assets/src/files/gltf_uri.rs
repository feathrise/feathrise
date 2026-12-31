//! 模型外链使用相对模型文件的 URI。场景复制、文件搬移和游戏导出共用同一套资产根内寻址。

use super::decode_gltf_uri;

pub fn is_model(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("glb") || e.eq_ignore_ascii_case("gltf"))
}

/// 只接受标准外链字段，避免把扩展、extras 或作者备注中名为 uri 的文字当成文件。
pub fn is_resource(pointer: &str) -> bool {
    pointer.strip_prefix("/images/").or_else(|| pointer.strip_prefix("/buffers/"))
        .and_then(|s| s.strip_suffix("/uri"))
        .is_some_and(|s| s.parse::<usize>().is_ok())
}

pub struct GltfUri<'a> {
    /// 以资产根为基准的解码后目标，相对路径中不再含父级跳转。
    pub resource: String,
    relative: String,
    suffix: &'a str,
}

impl<'a> GltfUri<'a> {
    pub fn parse(owner: &str, uri: &'a str) -> Result<Option<Self>, String> {
        if uri.starts_with("data:") { return Ok(None); }
        let (path, suffix) = uri.find(['?', '#']).map_or((uri, ""), |index| uri.split_at(index));
        let relative = decode_gltf_uri(path)?;
        if relative.is_empty() || relative.starts_with('/') || relative.contains([':', '\0', '\\']) {
            return Err("模型外链必须使用本地相对 URI".into());
        }
        let resource = resolve_relative(owner, &relative).ok_or("模型外链越出资产根")?;
        Ok(Some(Self { resource, relative, suffix }))
    }

    /// 同目录搬移且相对关系不变时保留原字符串，包括原有转义方式。其余情况逐字节编码 UTF-8。
    pub fn rebased(&self, owner: &str, resource: &str) -> Option<String> {
        if resolve_relative(owner, &self.relative).as_deref() == Some(resource) { return None; }
        let parent = parent_components(owner);
        let common = parent.iter().copied().zip(resource.split('/')).take_while(|(a, b)| a == b).count();
        let mut path = "../".repeat(parent.len() - common);
        path.push_str(&resource.split('/').skip(common).collect::<Vec<_>>().join("/"));
        let mut encoded = String::new();
        for byte in path.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') {
                encoded.push(byte as char);
            } else {
                use std::fmt::Write as _;
                let _ = write!(encoded, "%{byte:02X}");
            }
        }
        encoded.push_str(self.suffix);
        Some(encoded)
    }
}

fn parent_components(owner: &str) -> Vec<&str> {
    owner.rsplit_once('/').map_or_else(Vec::new, |(parent, _)| parent.split('/').collect())
}

fn resolve_relative(owner: &str, relative: &str) -> Option<String> {
    let mut components = parent_components(owner);
    for component in relative.split('/') {
        match component {
            "" | "." => {}
            ".." => { components.pop()?; }
            _ => components.push(component),
        }
    }
    (!components.is_empty()).then(|| components.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gltf_uri_rebase_preserves_escapes_and_root_boundaries() {
        let link = GltfUri::parse("models/v1/tree.glb", "../叶%20片.png#v").unwrap().unwrap();
        assert_eq!(link.resource, "models/叶 片.png");
        assert_eq!(link.rebased("materials/v1/tree.glb", "materials/叶 片.png"), None);
        assert_eq!(link.rebased("tree.glb", "图/叶 #.png").as_deref(), Some("%E5%9B%BE/%E5%8F%B6%20%23.png#v"));
        for uri in ["../x", "%2E%2E/x", "%5C%5Cserver", "C:/x", "/x", "%zz"] {
            assert!(GltfUri::parse("tree.gltf", uri).is_err(), "{uri}");
        }
        assert!(GltfUri::parse("tree.glb", "data:image/png;base64,AA==").unwrap().is_none());
        assert!(is_resource("/images/0/uri") && is_resource("/buffers/10/uri"));
        assert!(!is_resource("/images/0/extras/uri"));
    }
}
