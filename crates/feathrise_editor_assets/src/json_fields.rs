//! 从完整验证的 JSON 中定位字符串原文。引用搜索和资产搬移共用字段规则与精确字节范围。

use serde::de::{DeserializeSeed, Error, MapAccess, SeqAccess, Visitor};
use std::{cell::Cell, fmt::{self, Write as _}, io::Read, ops::Range, path::Path};

pub fn asset_path_field(key: &str) -> bool {
    key == "path" || key.ends_with("_path") || key.ends_with("_paths")
}

/// 正式摆放的目标另存于 asset_target。文件和目录中的井号属于原路径，只有扩展名后的
/// 旧式子资源标签才拆出（保留开头的 #），例如 Tree #1.glb#Mesh0/Primitive0。
pub fn asset_path_label(value: &str) -> (&str, &str) {
    let Some(index) = value.rfind('#') else { return (value, ""); };
    let (path, label) = value.split_at(index);
    if label.contains('.') || !path.is_empty() && Path::new(path).extension().is_none() {
        (value, "")
    } else {
        (path, label) // 单独的 #Scene0 没有物理文件，交给路径校验拒绝。
    }
}

#[test]
fn asset_path_label_keeps_hashes_before_the_file_extension() {
    for path in ["scene/Tree #1.glb", "门#区/模型.Gltf", "a.glb#副本.glb", "a.glb#目录/门.glb"] {
        assert_eq!(asset_path_label(path), (path, ""));
        for label in ["#Scene0", "#Mesh0/Primitive0", "#Material0 (inverted)/std"] {
            let reference = format!("{path}{label}");
            assert_eq!(asset_path_label(&reference), (path, label));
        }
    }
    assert_eq!(asset_path_label("#Scene0"), ("", "#Scene0"));
}

/// 文件整理和缺失检查共用可写范围。名称、节点路径和任意用户文本仍可用于搜索。
pub fn authored_reference_document(path: &Path) -> bool {
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or_default();
    animation_controller_document(path) || name.eq_ignore_ascii_case("scene.glb") || name.ends_with(".json")
        && (name.contains(".scene_") || name.contains(".map_") || name.ends_with("presets.json") || name.ends_with(".preset.json"))
}

fn animation_controller_document(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.ends_with(".animation_controller.json"))
}

fn scene_placements_document(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.ends_with(".scene_placements.json"))
}

pub fn authored_asset_field(key: &str) -> bool {
    let key = key.strip_suffix("_paths").unwrap_or_else(|| key.strip_suffix("_path").unwrap_or(""));
    matches!(key, "asset" | "author_asset" | "model" | "mesh" | "material" | "glb" | "height" | "skybox" |
        "texture" | "source" | "peer_source" | "surface" | "surface_fields" | "vegetation" | "water" | "boundary" | "characters")
        || key.ends_with("_texture") || key.ends_with("_source") || key.ends_with("_array")
}

#[derive(Clone, Copy)]
pub enum AuthoredAssetReference {
    Asset,
    AnimationController,
    AnimationModel,
}

impl AuthoredAssetReference {
    pub fn accepts_target(self, path: &str, fragment: &str) -> bool {
        match self {
            Self::Asset => true,
            Self::AnimationController => fragment.is_empty() && animation_controller_document(Path::new(path)),
            Self::AnimationModel => fragment.is_empty() && path.rsplit_once('.')
                .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("glb")),
        }
    }
}

#[derive(Clone, Copy)]
pub enum AuthoredJsonDocument {
    Generic,
    ScenePlacements,
    PlacementExtra,
    AnimationController,
}

impl AuthoredJsonDocument {
    pub fn from_path(path: &Path) -> Self {
        if scene_placements_document(path) { Self::ScenePlacements }
        else if animation_controller_document(path) { Self::AnimationController }
        else { Self::Generic }
    }

    /// 复制、整理和缺失重关联共用字段语义。控制器的备注、骨骼和片段名保持原值。
    pub fn asset_field(self, key: &str, pointer: &str) -> Option<AuthoredAssetReference> {
        let specific = match self {
            Self::ScenePlacements => array_entry_tail(pointer, "/placements").and_then(placement_asset_field),
            Self::PlacementExtra => placement_asset_field(pointer),
            Self::AnimationController if pointer == "/preview_model"
                || array_entry_tail(pointer, "/layers").and_then(|layer| array_entry_tail(layer, "/states"))
                    == Some("/clip/path") => Some(AuthoredAssetReference::AnimationModel),
            _ => None,
        };
        specific.or_else(|| authored_asset_field(key).then_some(AuthoredAssetReference::Asset))
    }
}

fn array_entry_tail<'a>(pointer: &'a str, field: &str) -> Option<&'a str> {
    let entry = pointer.strip_prefix(field)?.strip_prefix('/')?;
    let slash = entry.find('/')?;
    entry[..slash].parse::<usize>().ok()?;
    Some(&entry[slash..])
}

/// 相对于已识别的正式摆放记录，确定可迁移的文件级引用。
pub fn placement_asset_field(pointer: &str) -> Option<AuthoredAssetReference> {
    match pointer {
        "/asset_path" => Some(AuthoredAssetReference::Asset),
        "/asset_target/animation_controller" => Some(AuthoredAssetReference::AnimationController),
        _ => None,
    }
}

/// 只识别 glTF 节点上由场景作者保存的摆放 extras。
pub fn placement_node(pointer: &str) -> Option<usize> {
    pointer.strip_prefix("/nodes/")?.strip_suffix("/extras/feathrise_placement")?.parse().ok()
}

/// DOM 改写和精确字节定位采用相同的 JSON Pointer 转义，属性名中的斜杠仍属于同一段。
pub fn push_pointer_key(pointer: &mut String, key: &str) {
    pointer.push('/');
    for ch in key.chars() {
        match ch { '~' => pointer.push_str("~0"), '/' => pointer.push_str("~1"), ch => pointer.push(ch) }
    }
}

pub fn push_pointer_index(pointer: &mut String, index: usize) {
    let _ = write!(pointer, "/{index}");
}

/// 数组元素沿用所属字段。调用者可以设置自己的查询预算，或在后台按文件完整处理。
pub fn visit_strings(
    source: &str, pointer_limit: Option<usize>, cancelled: &dyn Fn() -> bool,
    mut visit: impl FnMut(&str, &str, &str, Range<usize>) -> Result<(), String>,
) -> Result<(), String> {
    let position = Cell::new(0);
    let mut input = serde_json::Deserializer::from_reader(Cursor { bytes: source.as_bytes(), position: &position, cancelled });
    let mut walker = Walker { source, position: &position, pointer: String::new(), pointer_limit, visit: &mut visit };
    Seed { walker: &mut walker, key: "", start: 0 }.deserialize(&mut input).map_err(|error| error.to_string())?;
    input.end().map_err(|error| error.to_string())
}

struct Cursor<'a> { bytes: &'a [u8], position: &'a Cell<usize>, cancelled: &'a dyn Fn() -> bool }

impl Read for Cursor<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let at = self.position.get();
        if (at & 4095) == 0 && (self.cancelled)() {
            return Err(std::io::Error::other("引用查询已取消"));
        }
        if buffer.is_empty() || at == self.bytes.len() { return Ok(0); }
        // serde 的 IoRead 单字节预读；不能提前填满 buffer 并把游标误算为当前字符串结尾。
        buffer[0] = self.bytes[at];
        self.position.set(at + 1);
        Ok(1)
    }
}

type FieldVisitor<'a> = dyn FnMut(&str, &str, &str, Range<usize>) -> Result<(), String> + 'a;
struct Walker<'a> {
    source: &'a str, position: &'a Cell<usize>, pointer: String, pointer_limit: Option<usize>, visit: &'a mut FieldVisitor<'a>,
}
struct Seed<'a, 's> { walker: &'a mut Walker<'s>, key: &'a str, start: usize }

impl<'de> DeserializeSeed<'de> for Seed<'_, '_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(mut self, deserializer: D) -> Result<(), D::Error> {
        self.start = self.walker.position.get().saturating_sub(1);
        deserializer.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for Seed<'_, '_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result { f.write_str("有效 JSON 值") }
    fn visit_unit<E: Error>(self) -> Result<(), E> { Ok(()) }
    fn visit_bool<E: Error>(self, _: bool) -> Result<(), E> { Ok(()) }
    fn visit_i64<E: Error>(self, _: i64) -> Result<(), E> { Ok(()) }
    fn visit_u64<E: Error>(self, _: u64) -> Result<(), E> { Ok(()) }
    fn visit_f64<E: Error>(self, _: f64) -> Result<(), E> { Ok(()) }
    fn visit_str<E: Error>(self, value: &str) -> Result<(), E> {
        let end = self.walker.position.get();
        let offset = self.walker.source[self.start..end].find('"').ok_or_else(|| E::custom("无法定位 JSON 字符串"))?;
        if self.walker.source.as_bytes().get(end - 1) != Some(&b'"') { return Err(E::custom("JSON 字符串位置无效")); }
        (self.walker.visit)(&self.walker.pointer, self.key, value, self.start + offset..end).map_err(E::custom)
    }
    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<(), M::Error> {
        while let Some(key) = map.next_key::<String>()? {
            let len = self.walker.pointer.len();
            push_pointer_key(&mut self.walker.pointer, &key);
            self.walker.check_limit().map_err(M::Error::custom)?;
            map.next_value_seed(Seed { walker: self.walker, key: &key, start: 0 })?;
            self.walker.pointer.truncate(len);
        }
        Ok(())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        for index in 0usize.. {
            let len = self.walker.pointer.len();
            push_pointer_index(&mut self.walker.pointer, index);
            self.walker.check_limit().map_err(A::Error::custom)?;
            let next = seq.next_element_seed(Seed { walker: self.walker, key: self.key, start: 0 })?;
            self.walker.pointer.truncate(len);
            if next.is_none() { break; }
        }
        Ok(())
    }
}
impl Walker<'_> {
    fn check_limit(&self) -> Result<(), &'static str> {
        if self.pointer_limit.is_some_and(|limit| self.pointer.len() > limit) { Err("JSON字段路径超过检查预算") } else { Ok(()) }
    }
}
