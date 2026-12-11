//! 共享网格验收夹具：不同蒙皮、同一蒙皮和动态形态附件同时存在。

use super::{tree, *};

pub(super) const FIRST: usize = 65;
pub(super) const TARGET: usize = 66;
pub(super) const PEER: usize = 67;
pub(super) const RIGID: usize = 68;

/// 使用现有骨架夹具的原始顶点，分别见证共享网格、关节顺序和动态刚性附件。
pub(super) fn fixture() -> Result<Vec<u8>, String> {
    let source = tree::fixture()?;
    let json_len =
        u32::from_le_bytes(source[12..16].try_into().map_err(|_| "缺少 JSON 长度")?) as usize;
    let bin_header = 20 + json_len;
    let mut doc: Value =
        serde_json::from_slice(&source[20..bin_header]).map_err(|error| error.to_string())?;
    let mut bin = source[bin_header + 8..].to_vec();

    fn add(doc: &mut Value, bin: &mut Vec<u8>, data: &[f32], kind: &str, count: usize) -> usize {
        bin.resize(bin.len().next_multiple_of(4), 0);
        let offset = bin.len();
        bin.extend(data.iter().flat_map(|value| value.to_le_bytes()));
        let views = doc["bufferViews"]
            .as_array_mut()
            .expect("夹具缺少 bufferViews");
        let view = views.len();
        views.push(json!({"buffer":0,"byteOffset":offset,"byteLength":data.len() * 4}));
        let accessors = doc["accessors"].as_array_mut().expect("夹具缺少 accessors");
        let accessor = accessors.len();
        accessors.push(json!({"bufferView":view,"componentType":5126,"count":count,"type":kind}));
        accessor
    }

    // 明确提供法线，避免加载器为生成平面法线展开索引，破坏原顶点身份。
    let normals = add(&mut doc, &mut bin, &[0., 0., 1.].repeat(3), "VEC3", 3);
    let bind = [
        1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 2.5, 0., 0., 1.,
    ];
    let inverse = add(&mut doc, &mut bin, &bind.repeat(65), "MAT4", 65);
    let morph = add(
        &mut doc,
        &mut bin,
        &[0., 0., 0., 0., 0., 0., 0.5, 0.3, 0.],
        "VEC3",
        3,
    );
    doc["accessors"][morph]["min"] = json!([0., 0., 0.]);
    doc["accessors"][morph]["max"] = json!([0.5, 0.3, 0.]);
    let time = add(&mut doc, &mut bin, &[0., 1.], "SCALAR", 2);
    doc["accessors"][time]["min"] = json!([0.]);
    doc["accessors"][time]["max"] = json!([1.]);
    let rotation = add(
        &mut doc,
        &mut bin,
        &[0., 0., 0., 1., 0., 0., 0.5, 0.8660254],
        "VEC4",
        2,
    );
    let weights = add(&mut doc, &mut bin, &[0., 1.], "SCALAR", 2);

    for node in &mut doc["nodes"].as_array_mut().expect("夹具缺少节点")[..65] {
        node["translation"] = json!([0., 0., 0.]);
    }
    let primitive = &mut doc["meshes"][0]["primitives"][0];
    primitive["attributes"]["NORMAL"] = json!(normals);
    primitive["material"] = json!(0);
    let mut rigid = primitive.clone();
    rigid["attributes"]
        .as_object_mut()
        .expect("夹具缺少属性")
        .remove("JOINTS_0");
    rigid["attributes"]
        .as_object_mut()
        .expect("夹具缺少属性")
        .remove("WEIGHTS_0");
    rigid["targets"] = json!([{"POSITION":morph}]);
    rigid["material"] = json!(1);
    doc["meshes"]
        .as_array_mut()
        .expect("夹具缺少网格")
        .push(json!({"name":"RigidMorphMesh","weights":[0.],"primitives":[rigid]}));
    // 第二套 skin 使用反序关节和独立逆绑定，使两个不同 skin 的实际画面可分辨。
    doc["skins"]
        .as_array_mut()
        .expect("夹具缺少 skin")
        .push(json!({
            "joints":(0..65).rev().collect::<Vec<_>>(),"skeleton":0,"inverseBindMatrices":inverse
        }));
    doc["nodes"][FIRST]["name"] = json!("SharedFirst");
    doc["nodes"].as_array_mut().expect("夹具缺少节点").extend([
        json!({"name":"SharedTarget","mesh":0,"skin":1,"extras":{"witness":"target"}}),
        json!({"name":"SharedPeer","mesh":0,"skin":0,"extras":{"witness":"same-skin"}}),
        json!({"name":"RigidMorph","mesh":1,"translation":[-2.5,0.,0.],"extras":{"witness":"rigid"}}),
    ]);
    doc["scenes"][0]["nodes"] = json!([0, FIRST, TARGET, PEER, RIGID]);
    doc["extensionsUsed"] = json!(["KHR_materials_unlit"]);
    doc["materials"] = json!([
        {"name":"SharedRed","doubleSided":true,"pbrMetallicRoughness":{"baseColorFactor":[1.,0.,0.,1.]},"extensions":{"KHR_materials_unlit":{}}},
        {"name":"RigidGreen","doubleSided":true,"pbrMetallicRoughness":{"baseColorFactor":[0.,1.,0.,1.]},"extensions":{"KHR_materials_unlit":{}}}
    ]);
    doc["animations"] = json!([{"name":"JointAndMorph","samplers":[
        {"input":time,"output":rotation},{"input":time,"output":weights}
    ],"channels":[
        {"sampler":0,"target":{"node":64,"path":"rotation"}},
        {"sampler":1,"target":{"node":RIGID,"path":"weights"}}
    ]}]);
    bin.resize(bin.len().next_multiple_of(4), 0);
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    let mut header = serde_json::to_vec(&doc).map_err(|error| error.to_string())?;
    header.resize(header.len().next_multiple_of(4), b' ');
    let total = u32::try_from(28 + header.len() + bin.len()).map_err(|_| "夹具过大")?;
    let mut bytes = Vec::with_capacity(total as usize);
    bytes.extend_from_slice(b"glTF");
    bytes.extend_from_slice(&2_u32.to_le_bytes());
    bytes.extend_from_slice(&total.to_le_bytes());
    bytes.extend_from_slice(&(header.len() as u32).to_le_bytes());
    bytes.extend_from_slice(b"JSON");
    bytes.extend_from_slice(&header);
    bytes.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    bytes.extend_from_slice(b"BIN\0");
    bytes.extend_from_slice(&bin);
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_has_shared_mesh_distinct_skins_and_animated_rigid_morph() {
        let bytes = fixture().unwrap();
        if let Some(path) = std::env::var_os("FEATHRISE_SHARED_SKIN_FIXTURE_CAPTURE") {
            use std::io::Write;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .unwrap()
                .write_all(&bytes)
                .unwrap();
        }
        let doc = gltf::Gltf::from_slice(&bytes).unwrap();
        let node = |index| doc.nodes().nth(index).unwrap();
        assert_eq!(
            node(FIRST).mesh().unwrap().index(),
            node(TARGET).mesh().unwrap().index()
        );
        assert_eq!(
            node(FIRST).mesh().unwrap().index(),
            node(PEER).mesh().unwrap().index()
        );
        assert_eq!(
            node(FIRST).skin().unwrap().index(),
            node(PEER).skin().unwrap().index()
        );
        assert_ne!(
            node(FIRST).skin().unwrap().index(),
            node(TARGET).skin().unwrap().index()
        );
        assert_eq!(
            node(FIRST).skin().unwrap().joints().next().unwrap().index(),
            0
        );
        assert_eq!(
            node(TARGET)
                .skin()
                .unwrap()
                .joints()
                .next()
                .unwrap()
                .index(),
            64
        );
        let primitive = node(TARGET).mesh().unwrap().primitives().next().unwrap();
        let reader = primitive.reader(|_| doc.blob.as_deref());
        assert_eq!(reader.read_normals().unwrap().count(), 3);
        assert_eq!(
            reader
                .read_indices()
                .unwrap()
                .into_u32()
                .collect::<Vec<_>>(),
            [0, 1, 2]
        );
        assert!(node(RIGID).skin().is_none());
        assert_eq!(
            node(RIGID)
                .mesh()
                .unwrap()
                .primitives()
                .next()
                .unwrap()
                .morph_targets()
                .count(),
            1
        );
        let channels: Vec<_> = doc
            .animations()
            .flat_map(|clip| clip.channels())
            .map(|channel| (channel.target().node().index(), channel.target().property()))
            .collect();
        assert!(channels.contains(&(64, gltf::animation::Property::Rotation)));
        assert!(channels.contains(&(RIGID, gltf::animation::Property::MorphTargetWeights)));
    }
}
