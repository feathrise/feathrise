//! 源网格在 glTF 节点上的属性读写。写入前先校验，保留其他工具的扩展字段。

use feathrise_editor_animation_model::data::GlbStructure;
use feathrise_editor_scene_model::source_glbs::{SourceMeshHeight, SourceMeshProperties};
use feathrise_scene_content::MeshLodPolicy;
use serde_json::Value;

const KEY: &str = "feathrise_mesh_properties";

fn validate(properties: SourceMeshProperties) -> Result<(), String> {
    if matches!(properties.height, Some(SourceMeshHeight::FollowTerrain { offset }) if !offset.is_finite())
    {
        return Err("源网格跟随地形的高度偏移必须为有限值".into());
    }
    MeshLodPolicy {
        display: properties.display_lod.unwrap_or_default(),
        collision: properties.collision_lod.unwrap_or_default(),
    }
    .validate()
}

pub fn read(document: &GlbStructure, node: usize) -> Result<SourceMeshProperties, String> {
    document.node_extra(node, KEY)?.map_or_else(
        || Ok(SourceMeshProperties::default()),
        |value| {
            serde_json::from_value(value.clone())
                .map_err(|error| format!("源 GLB 的子网格属性格式无效：{error}"))
        },
    )
}

pub fn write(
    properties: SourceMeshProperties,
    document: &mut GlbStructure,
    node: usize,
) -> Result<(), String> {
    validate(properties)?;
    let mut extras = document
        .node_extra(node, KEY)?
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for field in ["height", "collision", "display_lod", "collision_lod"] {
        extras.remove(field); // 恢复继承时移除该项；未知字段留给写入它的工具。
    }
    let Value::Object(known) = serde_json::to_value(properties).map_err(|error| error.to_string())?
    else {
        return Err("源网格属性未编码为对象".into());
    };
    extras.extend(known);
    document.set_node_extra(
        node,
        KEY,
        (!extras.is_empty()).then_some(Value::Object(extras)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_scene_content::MeshLodMode;
    use serde_json::json;

    fn document_with_unknown_extras() -> GlbStructure {
        let mut json = serde_json::to_vec(&json!({
            "asset":{"version":"2.0"}, "scenes":[{"nodes":[0,1]}],
            "nodes":[{"mesh":0,"extras":{"author_marker":"keep","feathrise_mesh_properties":{"future":42}}},{"mesh":0}],
            "meshes":[{"primitives":[]}]
        })).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let len = json.len() as u32;
        let mut bytes = b"glTF".to_vec();
        for word in [2, len + 20, len, 0x4e4f_534a] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend(json);

        GlbStructure::from_bytes(&bytes).unwrap()
    }

    #[test]
    fn non_finite_height_rejects_the_write_before_changing_the_document() {
        let mut doc = document_with_unknown_extras();
        let before = doc.encode().unwrap();
        let settings = SourceMeshProperties {
            height: Some(SourceMeshHeight::FollowTerrain { offset: f32::NAN }),
            ..Default::default()
        };
        assert!(write(settings, &mut doc, 0).is_err());
        assert_eq!(doc.encode().unwrap(), before);
    }

    #[test]
    fn source_mesh_overrides_roundtrip_without_changing_other_nodes_or_metadata() {
        let mut doc = document_with_unknown_extras();
        let settings = SourceMeshProperties {
            height: Some(SourceMeshHeight::FollowTerrain { offset: 2.5 }),
            collision: Some(false),
            display_lod: Some(MeshLodMode::Disabled),
            collision_lod: Some(MeshLodMode::Inherit),
        };
        assert_eq!(
            read(&doc, 0).unwrap(),
            SourceMeshProperties::default()
        );
        write(settings, &mut doc, 0).unwrap();
        let mut saved = GlbStructure::from_bytes(&doc.encode().unwrap()).unwrap();
        assert_eq!(read(&saved, 0).unwrap(), settings);
        assert_eq!(
            read(&saved, 1).unwrap(),
            SourceMeshProperties::default()
        );
        assert_eq!(
            saved.node_extra(0, "author_marker").unwrap(),
            Some(&json!("keep"))
        );
        assert_eq!(
            saved.node_extra(0, KEY).unwrap(),
            Some(&json!({
                "height":{"mode":"follow_terrain","offset":2.5}, "collision":false,
                "display_lod":{"mode":"disabled"}, "collision_lod":{"mode":"inherit"}, "future":42
            }))
        );
        write(SourceMeshProperties::default(), &mut saved, 0).unwrap();
        assert_eq!(
            saved.node_extra(0, KEY).unwrap(),
            Some(&json!({"future":42}))
        );
    }
}
