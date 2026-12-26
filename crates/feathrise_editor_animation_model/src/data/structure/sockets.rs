//! 挂点是普通 GLB 空子节点。沿用父骨骼的局部空间，不改蒙皮、绑定矩阵或既有动画。

use super::{GlbParent, GlbStructure, list, object_at};
use feathrise_scene_content::sockets;
use serde_json::json;

impl GlbStructure {
    pub(super) fn check_socket_name(&self, name: &str, current: Option<usize>) -> Result<(), String> {
        if !sockets::valid(name) {
            return Err("请输入有效的 Socket_ 挂点名称".into());
        }
        // 装备按名称找节点，跨骨骼重名也会产生歧义。不能自动追加序号改变约定。
        if list(&self.json, "nodes")?.iter().enumerate().any(|(i, node)|
            Some(i) != current && node["name"].as_str() == Some(name))
        {
            return Err("此 GLB 中已有同名挂点".into());
        }
        Ok(())
    }

    pub fn create_socket(&mut self, parent: usize, name: &str) -> Result<usize, String> {
        self.check_socket_name(name, None)?;
        self.append_node(GlbParent::Node(parent), json!({ "name": name }))
    }

    pub fn remove_socket(&mut self, index: usize) -> Result<(), String> {
        let node = object_at(&self.json, "nodes", index)?;
        // 导入资产也可能使用 Socket_ 前缀。拒绝同时携带几何、扩展或其他作者数据的节点。
        if !node["name"].as_str().is_some_and(sockets::valid) || !self.node(index)?.children.is_empty()
            || node.as_object().unwrap().keys().any(|key| !matches!(key.as_str(),
                "name" | "translation" | "rotation" | "scale" | "matrix" | "children"))
        {
            return Err("只能删除没有内容的空挂点".into());
        }
        self.detach_empty_node(index)?;
        // 不重排后续节点。清除游离节点上的名称，允许在别处重新创建同名挂点。
        self.json["nodes"][index] = json!({});
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::tests::test_scene;

    #[test]
    fn legacy_socket_names_can_be_retired_and_only_actual_animation_targets_block_removal() {
        let doc = test_scene(&json!({
            "asset":{"version":"2.0"}, "scenes":[{"nodes":[0]}],
            "nodes":[{"name":"Socket_Weapon","children":[1]}, {"name":"Socket_Tip"}]
        }));
        let mut draft = doc.source_structure().clone();
        draft.rename_node(0, "Weapon").unwrap();
        assert!(draft.rename_node(0, "Socket_Tip").is_err());
        let mut saved = GlbStructure::from_bytes(&draft.encode().unwrap()).unwrap();
        assert_eq!(saved.node_path_in_scene(0, 1).unwrap(), ["Weapon", "Socket_Tip"]);
        let pointer = |path| json!({"path":"pointer","extensions":{"KHR_animation_pointer":{"pointer":path}}});
        for target in [json!({"node":1,"path":"translation"}), json!({"node":1,"path":"weights"}),
            pointer("/nodes/1/rotation"), pointer("/nodes/invalid/translation")] {
            saved.json["animations"] = json!([{"channels":[{"target":target}]}]);
            let before = saved.json.clone();
            assert!(saved.remove_socket(1).is_err());
            assert_eq!(saved.json, before);
        }
        // 武器常带独立发光动画，与空挂点无关。改名再保存仍须保持其通道不变。
        let channels = json!([{"target":pointer("/materials/0/emissiveFactor")},{"target":{"node":0,"path":"scale"}}]);
        saved.json["animations"] = json!([{"channels":channels}]);
        saved.remove_socket(1).unwrap();
        let reopened = GlbStructure::from_bytes(&saved.encode().unwrap()).unwrap();
        assert_eq!(reopened.json["animations"][0]["channels"], channels);
        assert!(reopened.node(0).unwrap().children.is_empty());
    }
}
