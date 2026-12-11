//! 多作者蒙皮文件中的局部外部修改及回退写回。

use super::*;
use crate::weights::asset::{chunks, decode};
use feathrise_editor_animation_model::data::GlbStructure;
use serde_json::{Value, json};

fn add_author_node(bytes: &[u8]) -> (Vec<u8>, usize) {
    let (definition, bin) = chunks(bytes).unwrap();
    let mut value: Value = serde_json::from_slice(&bytes[definition]).unwrap();
    let second = value["nodes"].as_array().unwrap().len();
    let mut node = value["nodes"][0].clone();
    node["name"] = json!("other author");
    node["extras"]["author"] = json!("keep second author");
    value["nodes"].as_array_mut().unwrap().push(node);
    value["scenes"][0]["nodes"].as_array_mut().unwrap().push(json!(second));

    let binary = &bytes[bin];
    let mut definition = serde_json::to_vec(&value).unwrap();
    definition.resize(definition.len().next_multiple_of(4), b' ');
    let mut output = b"glTF".to_vec();
    output.extend(2_u32.to_le_bytes());
    output.extend(u32::try_from(28 + definition.len() + binary.len()).unwrap().to_le_bytes());
    output.extend(u32::try_from(definition.len()).unwrap().to_le_bytes());
    output.extend(b"JSON");
    output.extend(definition);
    output.extend(u32::try_from(binary.len()).unwrap().to_le_bytes());
    output.extend(b"BIN\0");
    output.extend(binary);
    (output, second)
}

#[test]
fn external_edit_of_one_partition_does_not_discard_other_author_after_save() {
    let cancel = AtomicBool::new(false);
    let wide = super::partition_tests::wide_skin_fixture();
    let (bytes, other_author) = add_author_node(&wide);
    let original = decode(Arc::new(GlbStructure::from_bytes(&bytes).unwrap()), &cancel).unwrap();
    assert_eq!(original.surfaces.len(), 2);
    let extra = original.surfaces[0].info.skin.joints.len() - 1;
    assert!(extra > u16::MAX as usize);
    let draft = original.surfaces.iter().enumerate().map(|(index, surface)| {
        let mut rows = surface.info.original.to_vec();
        rows[extra].joints[0] = extra;
        let last = rows.last_mut().unwrap();
        // 给两个作者节点的原顶点写不同状态，同一个网格和 skin 不得合并身份。
        last.joints[0] = if index == 0 { extra } else { extra - 1 };
        Arc::from(rows)
    }).collect::<Vec<_>>();
    let saved = encode_bytes(&original, &draft, &cancel).unwrap();
    let structure = GlbStructure::from_bytes(&saved).unwrap();
    let all = structure.author_skin_parts(&cancel).unwrap();
    assert_eq!(all.nodes.keys().copied().collect::<Vec<_>>(), [0, other_author]);
    let held_part = all.nodes[&other_author].parts[0].mesh;

    let standard = gltf::Gltf::from_slice(&saved).unwrap();
    let first = standard.nodes().next().unwrap().mesh().unwrap().primitives().next().unwrap();
    let texcoords = first.get(&gltf::Semantic::TexCoords(0)).unwrap();
    let (_, bin) = chunks(&saved).unwrap();
    let offset = bin.start + texcoords.view().unwrap().offset() + texcoords.offset() + 4;
    let mut external = saved.as_ref().clone();
    external[offset..offset + 4].copy_from_slice(&0.625_f32.to_le_bytes());
    let source = Arc::new(GlbStructure::from_bytes(&external).unwrap());
    let editable = decode(source.clone(), &cancel).expect("合法的标准片仍应能编辑");
    assert!(editable.fallback_reason.is_some());
    let other = editable.surfaces.iter().filter(|surface| surface.info.node == other_author).collect::<Vec<_>>();
    assert_eq!(other.len(), 1);
    let preserved = &other[0].info;
    assert_eq!((preserved.mesh, preserved.skin.index), (0, 0));
    assert_eq!(preserved.skin.joints.len(), extra + 1);
    assert_eq!(preserved.original.as_ref(), draft[1].as_ref());

    let mut next = editable.surfaces.iter().map(|surface| surface.info.original.clone()).collect::<Vec<_>>();
    let first = editable.surfaces.iter().position(|surface| surface.info.node == 0).unwrap();
    let mut changed = next[first].to_vec();
    let skin = &editable.surfaces[first].info.skin;
    changed[0].joints[0] = (changed[0].joints[0] + 1) % skin.joints.len();
    let chosen = skin.joints[changed[0].joints[0]].node;
    next[first] = changed.into();
    let edited = encode_bytes(&editable, &next, &cancel).expect("普通保存只应解除失效的作者关联");
    assert_eq!(source.encode().unwrap(), external, "保留外部来源的冻结原字节");

    let edited_structure = Arc::new(GlbStructure::from_bytes(&edited).unwrap());
    let authored = edited_structure.author_skin_parts(&cancel).unwrap();
    assert_eq!(authored.nodes.keys().copied().collect::<Vec<_>>(), [other_author]);
    assert_eq!(authored.nodes[&other_author].parts[0].mesh, held_part);
    let reopened = decode(edited_structure, &cancel).unwrap();
    let other = reopened.surfaces.iter().find(|surface| surface.info.node == other_author).unwrap();
    assert_eq!(other.info.original.as_ref(), draft[1].as_ref());
    assert_eq!(other.geometry(), original.surfaces[1].geometry());
    assert_eq!(other.info.skin.joints.len(), extra + 1);
    let first = reopened.surfaces.iter().find(|surface| surface.info.node == 0).unwrap();
    assert_eq!(first.info.skin.joints[first.info.original[0].joints[0]].node, chosen);

    let standard = gltf::Gltf::from_slice(&edited).unwrap();
    let first = standard.nodes().next().unwrap().mesh().unwrap().primitives().next().unwrap();
    let uv = first.reader(|_| standard.blob.as_deref()).read_tex_coords(0).unwrap().into_f32().next().unwrap();
    assert_eq!(uv[1], 0.625);
}
