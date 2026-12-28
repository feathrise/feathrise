//! 独占夹具只复用工程目录验收的 GLB 打包器。动作源没有网格，不能靠加载外部角色完成播放。
use super::{Glb, Value, json};
use bevy::prelude::{Mat4, Quat, Vec3};
use feathrise_editor_animation::workflow_validation::multi_source::{CLIPS, EVENTS, PROBE, SIGNS};

fn rig(start: usize) -> [Value; 2] {
    [json!({"name":"Root","children":[start+1]}), json!({"name":"Joint","translation":[0,0.65,0]})]
}

pub(in crate::project_browser_validation) fn motion(index: usize) -> Vec<u8> {
    let mut glb = Glb::default();
    let time = glb.floats([0., 0.5, 1.], 3, "SCALAR");
    glb.accessors[time]["min"] = json!([0.]);
    glb.accessors[time]["max"] = json!([1.]);
    let sign = SIGNS[index];
    let rotation = glb.floats(
        [Quat::IDENTITY, Quat::from_rotation_z(-0.4 * sign), Quat::IDENTITY].into_iter().flat_map(|q| q.to_array()),
        3,
        "VEC4",
    );
    let translation = glb.floats([0., 0.65, 0., 0.35 * sign, 0.65, 0., 0., 0.65, 0.], 3, "VEC3");
    glb.document = json!({
        "scene":0, "scenes":[{"nodes":[0]}], "nodes":rig(0),
        "animations":[{"name":CLIPS[0],
            "samplers":[{"input":time,"output":rotation},{"input":time,"output":translation}],
            "channels":[{"sampler":0,"target":{"node":0,"path":"rotation"}},
                        {"sampler":1,"target":{"node":1,"path":"translation"}}],
            "extras":{"feathriseEvents":[{"name":EVENTS[index],"start":0.5,"params":{"source":index}}]}}]
    });
    glb.finish()
}

pub(in crate::project_browser_validation) fn actor() -> Vec<u8> {
    let mut glb = Glb::default();
    let positions = glb.floats([-0.22, 0., 0., 0.22, 0., 0., 0.22, 1.3, 0., -0.22, 1.3, 0.], 4, "VEC3");
    glb.accessors[positions]["min"] = json!([-0.22, 0., 0.]);
    glb.accessors[positions]["max"] = json!([0.22, 1.3, 0.]);
    let normals = glb.floats([0., 0., 1.].repeat(4), 4, "VEC3");
    let uv = glb.floats([0., 0., 1., 0., 1., 1., 0., 1.], 4, "VEC2");
    let joints = glb.accessor([0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0], 5121, 4, "VEC4");
    let weights = glb.floats([1., 0., 0., 0.].repeat(4), 4, "VEC4");
    let triangles = glb.accessor([0u16, 1, 2, 0, 2, 3].into_iter().flat_map(u16::to_le_bytes), 5123, 6, "SCALAR");
    let bind = glb.floats(
        [Mat4::IDENTITY, Mat4::from_translation(Vec3::new(0., -0.65, 0.))].into_iter().flat_map(|m| m.to_cols_array()),
        2,
        "MAT4",
    );
    let view = glb.albedo();
    // 两套同名骨架均被 Scene0 的独立网格节点使用。故意选择第二套，误取第一套必须暴露。
    let [a, b] = rig(0);
    let [c, d] = rig(3);
    glb.document = json!({
        "scene":0, "scenes":[{"nodes":[0,2,3,5]}],
        "nodes":[a,b,{"name":"Decoy","mesh":0,"skin":0},c,d,{"name":"Hero","mesh":0,"skin":1}],
        "skins":[{"name":"OtherRig","joints":[0,1],"skeleton":0,"inverseBindMatrices":bind},
                 {"name":"ChosenRig","joints":[3,4],"skeleton":3,"inverseBindMatrices":bind}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":positions,"NORMAL":normals,"TEXCOORD_0":uv,
            "JOINTS_0":joints,"WEIGHTS_0":weights},"indices":triangles,"material":0}]}],
        "materials":[{"name":"Silk","doubleSided":true,"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}},
            {"name":"BadProbe","extensions":{(PROBE):{"texture":0}}}],
        "extensionsUsed":[PROBE],
        "samplers":[{"wrapS":33071,"wrapT":33648}], "textures":[{"source":0,"sampler":0}],
        "images":[{"mimeType":"image/png","bufferView":view}]
    });
    glb.finish()
}
