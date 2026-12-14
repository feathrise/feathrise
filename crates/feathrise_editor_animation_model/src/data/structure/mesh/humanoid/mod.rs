//! 独立 GLB 的基础人形。参数只用于创建，生成后就是普通的可编辑三角网格。
mod geometry;
mod strips;

use super::super::{GlbParent, attach};
use super::{GlbStructure, Vec3, append_accessor, append_indices, json, list, push};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HumanoidPose {
    #[default]
    T,
    A,
}

/// 长度均为米。肩宽取两肩关节间距，臂长含手，腿长取鞋底至裆底的内侧长度。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HumanoidSpec {
    pub height: f32,
    pub shoulders: f32,
    pub waist: f32,
    pub heads: f32,
    pub arm: f32,
    pub leg: f32,
    pub pose: HumanoidPose,
}

impl Default for HumanoidSpec {
    fn default() -> Self {
        Self {
            height: 1.76,
            shoulders: 0.40,
            waist: 0.76,
            heads: 7.5,
            arm: 0.69,
            leg: 0.81,
            pose: HumanoidPose::T,
        }
    }
}

impl HumanoidSpec {
    pub fn with_height(self, height: f32) -> Self {
        let scale = height / self.height;
        Self {
            height,
            shoulders: self.shoulders * scale,
            waist: self.waist * scale,
            arm: self.arm * scale,
            leg: self.leg * scale,
            ..self
        }
    }

    fn shoulder_y(self) -> f32 {
        self.height * (1.0 - self.heads.recip() - 0.055)
    }

    pub fn validate(self) -> Result<(), String> {
        if ![
            self.height,
            self.shoulders,
            self.waist,
            self.heads,
            self.arm,
            self.leg,
        ]
        .into_iter()
        .all(|v| v.is_finite() && v > 0.0)
        {
            return Err("身高、肩宽、腰围、头身比、臂长和腿长都须是大于零的有限数".into());
        }
        // 腰、胸环位于髋顶和腋下之间，肩关节应在颈根外侧，避免接环反折。
        if self.shoulder_y() - 0.054 * self.height <= self.leg + 0.034 * self.height {
            return Err("躯干没有足够空间连接肩膀与胯部，请缩短腿长或增大头身比".into());
        }
        if self.shoulders * 0.44 * 0.91 <= self.height * 0.044 {
            return Err("肩峰落在颈根以内，请增加肩宽".into());
        }
        if self.pose == HumanoidPose::A && self.arm * geometry::DROP.sin() >= self.shoulder_y() {
            return Err("A 姿势指尖将低于脚底，请缩短臂长或改用 T 姿势".into());
        }
        Ok(())
    }
}

impl GlbStructure {
    /// 和其他源网格共用命名、属性写入与缓冲发布。校验或构建失败时不改动原文档。
    pub fn append_humanoid(
        &mut self,
        parent: GlbParent,
        spec: HumanoidSpec,
    ) -> Result<usize, String> {
        spec.validate()?;
        let name = self.new_mesh_name(parent, "基础人形")?;
        let body = geometry::generate(spec)?;
        let mut output = self.append_output()?;
        let mut draft = self.json.clone();
        let bin = &mut output.bytes;
        let position = append_accessor(&mut draft, bin, &body.positions, 3, false)?;
        draft["accessors"][position]["min"] = json!(body.min.to_array());
        draft["accessors"][position]["max"] = json!(body.max.to_array());
        let normal = append_accessor(&mut draft, bin, &body.normals, 3, false)?;
        let uv = append_accessor(&mut draft, bin, &body.uvs, 2, false)?;
        let indices = append_indices(&mut draft, bin, &body.indices)?;
        let material = list(&draft, "materials")?.len();
        push(
            &mut draft,
            "materials",
            json!({"name":name, "pbrMetallicRoughness":{
                "baseColorFactor":[0.48,0.63,0.68,1.0], "metallicFactor":0.0, "roughnessFactor":0.84
            }}),
        );
        let mesh = list(&draft, "meshes")?.len();
        push(
            &mut draft,
            "meshes",
            json!({"name":name, "primitives":[{
                "attributes":{"POSITION":position,"NORMAL":normal,"TEXCOORD_0":uv},
                "indices":indices,"material":material
            }]}),
        );
        let node = list(&draft, "nodes")?.len();
        push(&mut draft, "nodes", json!({"name":name,"mesh":mesh}));
        attach(&mut draft, parent, node);
        self.adopt_output(draft, output)?;
        Ok(node)
    }
}
