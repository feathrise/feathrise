//! 装配标记属于网格节点，同一节点的所有图元共用。只改作者属性，原蒙皮和骨架仍在完整 GLB 中。
use super::{GlbStructure, index_field, object_at};
use feathrise_scene_content::wearables::{self, Garment, KEY};

impl GlbStructure {
    pub fn garment(&self, node: usize) -> Result<Option<Garment>, String> {
        wearables::read(&object_at(&self.json, "nodes", node)?["extras"])
    }

    pub fn set_garment(&mut self, node: usize, garment: Option<Garment>) -> Result<bool, String> {
        let source = object_at(&self.json, "nodes", node)?;
        let previous = source["extras"].get(KEY);
        let Some(garment) = garment else {
            if previous.is_none() { return Ok(false); }
            self.set_node_extra(node, KEY, None)?;
            return Ok(true);
        };
        let invalid = "请选择已蒙皮的网格节点作为服装部件";
        for (field, list) in [("mesh", "meshes"), ("skin", "skins")] {
            index_field(source, field).and_then(|i| object_at(&self.json, list, i)).map_err(|_| invalid)?;
        }
        garment.validate()?;
        // SDK 拒绝未知格式。既有标记无法识别时不能覆盖；其余节点属性由公共写入入口保留。
        if self.garment(node)?.as_ref() == Some(&garment) { return Ok(false); }
        let next = serde_json::to_value(garment).map_err(|e| e.to_string())?;
        self.set_node_extra(node, KEY, Some(next))?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::tests::test_scene;
    use serde_json::json;

    #[test]
    fn garment_marker_edits_only_the_selected_node_and_rejects_invalid_settings_atomically() {
        let document = test_scene(&json!({
            "asset":{"version":"2.0"}, "scenes":[{"nodes":[0,1,2,3]}],
            "nodes":[{"name":"Bone"}, {"name":"Cloth","mesh":0,"skin":0,"extras":{"other":[2,3]}},
                {"name":"Body","mesh":0,"skin":0},{"name":"Loose","mesh":0}],
            "skins":[{"joints":[0]}], "meshes":[{"primitives":[]}]
        }));
        let mut structure = document.source_structure().clone();
        let marker = Garment { hide: vec!["Body".into()], tint: Some([1., 0.5, 0.25, 1.]) };
        for node in [0, 3, 4] { assert!(structure.set_garment(node, Some(marker.clone())).is_err()); }
        assert_eq!(structure.json(), document.source_structure().json());
        assert!(structure.set_garment(1, Some(marker.clone())).unwrap());
        assert!(!structure.set_garment(1, Some(marker.clone())).unwrap());
        let mut saved = GlbStructure::from_bytes(&structure.encode().unwrap()).unwrap();
        assert_eq!(saved.garment(1).unwrap(), Some(marker));
        assert_eq!(saved.garment(2).unwrap(), None);
        for bad in [
            Garment { hide: vec!["Body".into(), "Body".into()], tint: None },
            Garment { hide: vec![], tint: Some([1., 0., f32::NAN, 1.]) },
        ] {
            assert!(saved.set_garment(1, Some(bad)).is_err());
            assert_eq!(saved.json(), structure.json());
        }
        assert!(saved.set_garment(1, Some(Garment::default())).unwrap());
        assert_eq!(saved.json()["nodes"][1]["extras"][KEY], json!({}));
        assert!(saved.set_garment(1, None).unwrap());
        assert!(!saved.set_garment(1, None).unwrap());
        assert_eq!(saved.json(), document.source_structure().json());
        saved.set_node_extra(1, KEY, Some(json!({"future":42}))).unwrap();
        assert!(saved.set_garment(1, Some(Garment::default())).is_err());
        assert_eq!(saved.json()["nodes"][1]["extras"][KEY]["future"], 42);
    }
}
