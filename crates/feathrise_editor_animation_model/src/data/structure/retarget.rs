//! 重定向方案随目标角色 GLB 的结构草稿保存。来源只认骨架，不把动作名、文件路径和节点序号写进方案。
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
