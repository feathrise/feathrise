//! 角色自身定义跟随关节节点，跨文件方案按来源骨架保存。两者都进入目标 GLB 的结构草稿。
use super::{AnimationDocument, GlbStructure, json};
use crate::retarget::JointProfile;
use sha2::{Digest, Sha256};

const KEY: &str = "feathriseHumanoidMappings";

impl AnimationDocument {
    /// 顺序、动画和外层包装名称可以不同。静置姿势与父级关系由每次转换重新核对。
    pub fn humanoid_key(&self, candidates: &[usize]) -> String {
        let mut names: Vec<_> = candidates.iter().map(|&i| &self.nodes[i].name).collect();
        names.sort_unstable();
        let mut digest = Sha256::new();
        for name in names {
            digest.update((name.len() as u64).to_le_bytes());
            digest.update(name.as_bytes());
        }
        digest.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
    }

    pub fn humanoid_profile(&self, key: &str) -> Result<Option<JointProfile>, String> {
        self.source_structure().json()["asset"]["extras"][KEY].get(key)
            .map(|value| serde_json::from_value(value.clone())
                .map_err(|_| "角色文件中的人形映射方案格式不受支持".to_owned()))
            .transpose()
    }
}

impl GlbStructure {
    /// 节点级定义随骨架结构移动。显式值的校验与 SDK 加载器保持一致。
    pub fn joint_role(&self, index: usize) -> Result<Option<&str>, String> {
        feathrise_scene_content::humanoid::explicit(&self.json["nodes"][index]["extras"])
    }

    /// 只替换当前骨架候选内的显式部位，保留其他场景、节点名、原始动画目标和任意其他 extras。
    /// 预检整批再写，某个关节属性无法安全合并时，不能留下半张定义表。
    pub fn set_joint_definition(&mut self, candidates: &[usize], definition: &std::collections::BTreeMap<usize, String>)
        -> Result<bool, String> {
        use feathrise_scene_content::humanoid;
        let mut roles = std::collections::HashSet::new();
        let mut changes = Vec::new();
        let invalid = "人形定义包含已失效的关节或重复部位";
        for &node in candidates {
            let extras = super::object_at(&self.json, "nodes", node)?.get("extras");
            let current = extras.and_then(|value| value.get(humanoid::KEY));
            let desired = definition.get(&node);
            if let Some(role) = desired {
                humanoid::validate(role)?;
                if !roles.insert(role) { return Err(invalid.into()); }
                if extras.is_some_and(|value| !value.is_object()) {
                    return Err("关节的 extras 不是对象，无法保留原数据并写入人形定义".into());
                }
            }
            let next = desired.map(|role| json!(role));
            if current != next.as_ref() { changes.push((node, next)); }
        }
        if roles.len() != definition.len() { return Err(invalid.into()); }
        let changed = !changes.is_empty();
        self.ensure_bones_unlocked(changes.iter().map(|(node, _)| *node))?;
        for (node, next) in changes { self.set_node_extra(node, humanoid::KEY, next)?; }
        Ok(changed)
    }

    pub fn set_humanoid_profile(&mut self, key: &str, profile: &JointProfile) -> Result<bool, String> {
        let asset = self.json["asset"].as_object_mut().ok_or("GLB 缺少资产信息")?;
        let extras = asset.entry("extras").or_insert_with(|| json!({})).as_object_mut()
            .ok_or("GLB 资产的 extras 不是对象，无法保留原数据并写入方案")?;
        let profiles = extras.entry(KEY).or_insert_with(|| json!({})).as_object_mut()
            .ok_or("已有的骨架映射格式不受支持")?;
        let next = serde_json::to_value(profile).map_err(|e| e.to_string())?;
        if profiles.get(key) == Some(&next) { return Ok(false); }
        profiles.insert(key.to_owned(), next);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::tests::test_scene;
    use std::collections::BTreeMap;

    #[test]
    fn joint_definition_round_trips_only_selected_node_roles_and_preserves_unrelated_extras() {
        let doc = test_scene(&json!({
            "asset":{"version":"2.0","extras":{"feathriseHumanoidMappings":{"other":{}}}},
            "scenes":[{"nodes":[0,1]},{"nodes":[2]}],
            "nodes":[{"name":"A","extras":{"author":[1,2,3]}},
                {"name":"B","extras":{"feathriseJoint":"Head","locked":true}},
                {"name":"C","extras":{"feathriseJoint":"RightHand"}}]
        }));
        let mut draft = doc.source_structure().clone();
        let definition = BTreeMap::from([(0, "Head".to_owned())]);
        assert!(draft.set_joint_definition(&[0,1], &definition).unwrap());
        assert!(!draft.set_joint_definition(&[0,1], &definition).unwrap());
        let read = GlbStructure::from_bytes(&draft.encode().unwrap()).unwrap();
        assert_eq!(read.json["nodes"][0], json!({"name":"A","extras":{"author":[1,2,3],"feathriseJoint":"Head"}}));
        assert_eq!(read.json["nodes"][1], json!({"name":"B","extras":{"locked":true}}));
        assert_eq!(read.json["nodes"][2], doc.source_structure().json["nodes"][2]);
        assert_eq!(read.json["asset"], doc.source_structure().json["asset"]);
    }

    #[test]
    fn invalid_late_joint_cannot_partially_write_the_definition() {
        let doc = test_scene(&json!({"asset":{"version":"2.0"},"scenes":[{"nodes":[0,1]}],
            "nodes":[{"name":"A"},{"name":"B","extras":["foreign"]}]}));
        let mut draft = doc.source_structure().clone();
        for (node, role) in [(1, "Head"), (2, "Head"), (1, "Hips"), (1, "leftArm")] {
            let definition = BTreeMap::from([(0, "Hips".to_owned()), (node, role.to_owned())]);
            assert!(draft.set_joint_definition(&[0,1], &definition).is_err());
            assert_eq!(draft.json, doc.source_structure().json);
        }
    }
}
