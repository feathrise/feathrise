//! 核对真实 PNG 的通道值、节点配方回读与断开的图边，避免仅靠菜单选中态判断成功。

use super::{Graph, NodeKind, bake, preview};
use feathrise_editor_mesh_model::{surface::SWATCHES, tools::NodeAction::*};
use feathrise_editor_animation_model::data::MeshSurfaceEdit;
use serde_json::json;
use std::sync::atomic::AtomicBool;

#[test]
fn cancelled_graph_read_preview_and_bake_do_not_return_candidates() {
    let graph = Graph::default();
    let recipe = serde_json::to_value(&graph).unwrap();
    let cancel = AtomicBool::new(true);
    assert!(Graph::read(&recipe, &cancel).is_err());
    assert!(preview(&graph, &cancel).is_err());
    assert!(bake(&graph, &cancel).is_err());
}

#[test]
fn material_nodes_bake_linear_maps_and_srgb_then_reload_editable_inputs() {
    let cancel = AtomicBool::new(false);
    let mut g = Graph::default();
    g.edit(0, Tint, [0; 3]).unwrap();
    g.edit(1, Tint, [255; 3]).unwrap();
    let id = g.edit(1, Add(NodeKind::Mix), SWATCHES[0]).unwrap();
    g.edit(id, Output(1), [0; 3]).unwrap();
    g.edit(2, Output(2), [0; 3]).unwrap();
    g.edit(1, Output(3), [0; 3]).unwrap();
    let MeshSurfaceEdit::Nodes {
        base,
        recipe,
        factors,
        emissive,
    } = bake(&g, &cancel).unwrap()
    else {
        panic!()
    };
    let decode = |raw: &[u8]| image::load_from_memory(raw).unwrap().to_rgba8();
    let rgb = decode(&base);
    assert_eq!(rgb.dimensions(), (512, 512));
    assert_eq!(rgb.get_pixel(0, 0).0, [188, 188, 188, 255]);
    let mr = decode(&factors.unwrap());
    assert_eq!(mr.get_pixel(0, 0).0, [255, 128, 0, 255]);
    assert_eq!(mr.get_pixel(64, 0).0, [255, 128, 255, 255]);
    assert_eq!(decode(&emissive.unwrap()).get_pixel(0, 0).0, [255; 4]);
    let mut next = Graph::read(&recipe, &cancel).unwrap();
    assert_eq!(next.base(), id);
    assert_eq!(next.nodes()[id].inputs, [1, 0]);
    assert_eq!(preview(&next, &cancel).unwrap().data, preview(&g, &cancel).unwrap().data);
    next.edit(id, Link(1), [0; 3]).unwrap();
    assert_ne!(preview(&next, &cancel).unwrap().data, preview(&g, &cancel).unwrap().data);
    next.edit(id, Output(1), [0; 3]).unwrap();
    assert!(next.maps()[0].is_none());
}

#[test]
fn upstream_and_output_indices_survive_removal_but_dangling_or_cyclic_links_fail() {
    let cancel = AtomicBool::new(false);
    let mut g = Graph::default();
    assert!(g.edit(0, Remove, [0; 3]).is_err());
    let noise = g.edit(0, Add(NodeKind::Noise), [0; 3]).unwrap();
    g.edit(noise, Link(1), [0; 3]).unwrap();
    g.edit(noise, Output(3), [0; 3]).unwrap();
    g.edit(2, Remove, [0; 3]).unwrap();
    assert_eq!(g.maps()[2], Some(2));
    assert_eq!(g.base(), 2);
    let original = serde_json::to_value(&g).unwrap();
    assert!(Graph::read(&original, &cancel).is_ok());
    for (pointer, value) in [
        ("/base", 3),
        ("/nodes/2/inputs/0", 2),
        ("/nodes/2/amount", 0),
        ("/maps/0", 6),
        ("/version", 99),
    ] {
        let mut invalid = original.clone();
        *invalid.pointer_mut(pointer).unwrap() = json!(value);
        assert!(Graph::read(&invalid, &cancel).is_err(), "{pointer}");
    }
}

#[test]
fn procedural_inputs_and_color_edits_change_the_preview_and_bake_only_connected_maps() {
    let cancel = AtomicBool::new(false);
    let mut g = Graph::default();
    for kind in [NodeKind::Gradient, NodeKind::Noise, NodeKind::Multiply] {
        let index = g.edit(g.base(), Add(kind), [0; 3]).unwrap();
        let before = preview(&g, &cancel).unwrap().data;
        g.edit(
            index,
            Adjust(if kind == NodeKind::Multiply { -1 } else { 1 }),
            [0; 3],
        )
        .unwrap();
        assert_ne!(preview(&g, &cancel).unwrap().data, before);
    }
    assert!(matches!(
        bake(&g, &cancel).unwrap(),
        MeshSurfaceEdit::Nodes {
            factors: None,
            emissive: None,
            ..
        }
    ));
}
