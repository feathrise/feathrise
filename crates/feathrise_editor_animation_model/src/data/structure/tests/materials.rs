//! 材质表压缩只改变材质序号，不能改写图元编号、动画指针的属性路径或旧历史。

use super::*;
use crate::{data::MaterialSlot, resources::Edit};

#[path = "material_import.rs"]
mod material_import;

#[test]
fn clean_unused_materials_remaps_all_meshes_variants_and_animation_pointers_only() {
    let json = json!({
        "asset":{"version":"2.0"}, "scenes":[{"nodes":[0]}], "nodes":[{"mesh":0}],
        "extensionsUsed":["KHR_materials_variants", "KHR_animation_pointer"],
        "extensions":{"KHR_materials_variants":{"variants":[{"name":"变体"}]}},
        "meshes":[
            {"primitives":[{"attributes":{"POSITION":0},"material":5,
                "extensions":{"KHR_materials_variants":{"mappings":[{"material":2,"variants":[0]}]}}},
                {"attributes":{"POSITION":0}}], "extras":{"feathriseTopology":{"version":1}}},
            {"primitives":[{"attributes":{"POSITION":0},"material":1}]}
        ],
        "materials":[{"name":"删除"}, {"name":"未挂接网格"}, {"name":"仅变体"}, {"name":"删除"},
            {"name":"仅动画"}, {"name":"主材质","extras":{"feathriseMaterialNodes":{"value":5}}}],
        "animations":[{"channels":[
            {"target":{"path":"pointer","extensions":{"KHR_animation_pointer":{"pointer":"/materials/4/emissiveFactor/0"}}}},
            {"target":{"path":"pointer","extensions":{"KHR_animation_pointer":{"pointer":"/nodes/0/translation"}}}}
        ]}],
        "buffers":[{"byteLength":4}], "textures":[{"source":0}], "images":[{"name":"未使用的图片"}]
    });
    let mut glb = fixture(&json, &[1, 2, 3, 4]);
    assert_eq!(glb.clean_unused_materials().unwrap(), 2);
    let bytes = glb.encode().unwrap();
    let mut reopened = GlbStructure::from_bytes(&bytes).unwrap();
    let mut expected = json;
    let materials = expected["materials"].as_array_mut().unwrap();
    materials.remove(3);
    materials.remove(0);
    expected["meshes"][0]["primitives"][0]["material"] = json!(3);
    expected["meshes"][0]["primitives"][0]["extensions"]["KHR_materials_variants"]["mappings"][0]["material"] = json!(1);
    expected["meshes"][1]["primitives"][0]["material"] = json!(0);
    expected["animations"][0]["channels"][0]["target"]["extensions"]["KHR_animation_pointer"]["pointer"]
        = json!("/materials/2/emissiveFactor/0");
    assert_eq!(reopened.json, expected);
    assert_eq!(reopened.binary.as_ref(), &[1, 2, 3, 4]);
    assert!(reopened.chunks.iter().any(|chunk| chunk.kind == UNKNOWN_CHUNK));
    assert_eq!(reopened.clean_unused_materials().unwrap(), 0);
    assert_eq!(reopened.encode().unwrap(), bytes);
}

#[test]
fn clean_unused_materials_refuses_ambiguous_or_invalid_indices_atomically() {
    let mut glb = fixture(&json!({
        "asset":{"version":"2.0"}, "materials":[{},{}],
        "meshes":[{"primitives":[{"attributes":{},"material":1}]}]
    }), &[]);
    for invalid in [
        json!({"extensionsRequired":["VENDOR_opaque"]}),
        json!({"nodes":[{"extensions":{"VENDOR_material":{"index":0}}}]}),
        json!({"animations":[{"channels":[{"target":{"extensions":{"KHR_animation_pointer":{"pointer":"/materials/bad"}}}}]}]}),
        json!({"meshes":[{"primitives":[{"material":2}]}]}),
        json!({"meshes":[{"primitives":[{"extensions":{"KHR_materials_variants":{"mappings":[{"material":3}]}}}]}]})
    ] {
        let mut candidate = glb.clone();
        candidate.json.as_object_mut().unwrap().extend(invalid.as_object().unwrap().clone());
        let before = candidate.encode().unwrap();
        assert!(candidate.clean_unused_materials().is_err());
        assert_eq!(candidate.encode().unwrap(), before);
    }
    glb.json["meshes"][0]["primitives"][0].as_object_mut().unwrap().remove("material");
    assert_eq!(glb.clean_unused_materials().unwrap(), 2);
    assert!(glb.json.get("materials").is_none());
    assert_eq!(glb.clean_unused_materials().unwrap(), 0);
}

#[test]
fn clean_unused_materials_rebases_unsaved_instance_slots_and_retains_the_old_snapshot() {
    let glb = fixture(&json!({
        "asset":{"version":"2.0"}, "scenes":[{"nodes":[0,1]}], "nodes":[{"mesh":0},{"mesh":0}],
        "materials":[{},{"name":"原材质"},{"name":"替换材质"}],
        "meshes":[{"primitives":[{"attributes":{},"material":1}]}]
    }), &[]);
    let path = Path::new("slots.glb");
    let mut old = AnimationDocument::from_glb_bytes(path, glb.encode().unwrap()).unwrap();
    let first = MaterialSlot { node: 0, primitive: 0 };
    let second = MaterialSlot { node: 1, primitive: 0 };
    Edit::MaterialSlot(old.plan_material(first, 2).unwrap()).apply(&mut old, true).unwrap();
    let clean = |document: &AnimationDocument| document.edit_structure_if_changed(|draft|
        Ok(draft.clean_unused_materials()? != 0)).unwrap();
    let mut next = clean(&old).unwrap();
    assert_eq!(old.slot_material(first), Some(Some(2)));
    assert_eq!(next.slot_material(first), Some(Some(1)));
    assert_eq!(next.slot_material(second), Some(Some(0)));
    assert_eq!(next.disk_bytes(), old.disk_bytes());
    assert!(clean(&next).is_none());
    Edit::MaterialSlot(next.plan_material(second, 1).unwrap()).apply(&mut next, true).unwrap();
    let reopened = AnimationDocument::from_glb_bytes(path, next.encode().unwrap()).unwrap();
    assert_eq!(reopened.slot_material(first), Some(Some(1)));
    assert_eq!(reopened.slot_material(second), Some(Some(1)));
}
