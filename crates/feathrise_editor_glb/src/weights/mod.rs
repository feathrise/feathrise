//! 蒙皮源文档、草稿计算和编码的后台实现。

mod asset;
mod edit;
mod file;
mod garment;
mod influences;
mod posed;
mod skin_morph;
#[cfg(test)]
mod skin_morph_tests;
pub(crate) mod skin_partition;
mod spatial;
mod transfer;

use asset::Document;
use bevy::prelude::*;
use feathrise_editor_glb_model::{
    weights::{
        EditRequest, Geometry, Prepared, SurfaceInfo, VertexWeights, WeightDocument, WeightOperations,
    },
};
use std::sync::{Arc, atomic::AtomicBool};

pub(super) fn operations() -> WeightOperations {
    WeightOperations {
        load_structure: |structure, scene, cancel| Box::pin(async move { Ok(asset::decode_scene(structure, scene, &cancel)? as Arc<dyn WeightDocument>) }),
    }
}

impl WeightDocument for Document {
    fn has_position_morphs(&self) -> bool {
        self.skin_position_morph || self.rigid_position_morph
    }

    fn rest_matrices(&self, surface: usize) -> Option<Arc<Vec<Mat4>>> {
        self.surfaces.get(surface).map(|s| s.rest_matrices.clone())
    }

    fn surface_count(&self) -> usize {
        self.surfaces.len()
    }

    fn surface(&self, index: usize) -> &SurfaceInfo {
        &self.surfaces[index].info
    }

    fn source_fallback_reason(&self) -> Option<&str> {
        self.fallback_reason.as_deref()
    }

    fn source_geometry(&self, surface: usize) -> Option<(&[[f32; 3]], &[u32])> {
        self.surfaces.get(surface).map(|part| part.geometry())
    }

    fn rigid_count(&self) -> usize {
        self.rigid.len()
    }

    fn rigid_primitive(&self, index: usize) -> (usize, usize) {
        let part = &self.rigid[index];
        (part.mesh, part.primitive)
    }

    fn has_position_morph(&self, geometry: Geometry) -> bool {
        match geometry {
            Geometry::Skin(surface) => self.surfaces.get(surface).is_some_and(asset::Surface::has_position_morph),
            Geometry::Rigid(surface) => self.rigid.get(surface).is_some_and(asset::RigidSurface::has_position_morph),
        }
    }

    fn rest_positions(&self, surface: usize) -> &[Vec3] {
        &self.surfaces[surface].points.positions
    }

    fn rest_visible(&self, ray: Ray3d, point: Vec3, bias: f32) -> bool {
        self.occlusion.visible(ray, point, bias)
    }

    fn prepare(&self, request: EditRequest, cancel: &AtomicBool) -> Result<Prepared, String> {
        edit::prepare(self, request, cancel)
    }

    fn bind_garment(&self, body: usize, target: &mut feathrise_editor_animation_model::data::GlbStructure,
        garment: &feathrise_editor_animation_model::data::GlbStructure, node: usize,
        root: &std::path::Path, cancel: &AtomicBool) -> Result<(), String> {
        garment::bind(self, body, target, garment, node, root, cancel)
    }

    fn encode_bytes(&self, draft: &[Arc<[VertexWeights]>], cancel: &AtomicBool) -> Result<Arc<Vec<u8>>, String> {
        file::encode_bytes(self, draft, cancel)
    }

}

#[cfg(test)]
mod source_comparison_tests {
    use super::*;
    use feathrise_editor_animation_model::data::GlbStructure;

    #[test]
    fn saved_source_comparison_reads_actual_vertices_topology_and_weights() {
        let source = asset::tests::shared_fixture(false);
        let cancel = AtomicBool::new(false);
        let load = |bytes: &[u8]| asset::decode(Arc::new(GlbStructure::from_bytes(bytes).unwrap()), &cancel).unwrap();
        let before = load(&source);
        let equal = load(&source);
        let document = before.as_ref() as &dyn WeightDocument;
        assert!(document.verify_source_geometry_and_weights(equal.as_ref(), &cancel).is_ok());

        let mut moved = source.clone();
        let (_, binary) = asset::chunks(&moved).unwrap();
        moved[binary.start..binary.start + 4].copy_from_slice(&0.25_f32.to_le_bytes());
        assert!(document.verify_source_geometry_and_weights(load(&moved).as_ref(), &cancel).is_err());

        let mut reordered = source.clone();
        let (_, binary) = asset::chunks(&reordered).unwrap();
        reordered[binary.start + 36..binary.start + 42].copy_from_slice(&[1, 0, 0, 0, 2, 0]);
        assert!(document.verify_source_geometry_and_weights(load(&reordered).as_ref(), &cancel).is_err());

        let mut drafts: Vec<_> = before.surfaces.iter().map(|surface| surface.info.original.clone()).collect();
        let mut weights = drafts[0].to_vec();
        weights[0].weights = [0.5, 0.5, 0.0, 0.0];
        drafts[0] = weights.into();
        let changed = file::encode_bytes(&before, &drafts, &cancel).unwrap();
        assert!(document.verify_source_geometry_and_weights(load(&changed).as_ref(), &cancel).is_err());
        assert!(document.verify_source_geometry_and_weights(equal.as_ref(), &AtomicBool::new(true)).is_err());
    }

    #[test]
    fn saved_source_comparison_accepts_real_joint_slot_reordering() {
        use serde_json::{Value, json};
        let source = file::tests::fixture(false, false);
        let (json_chunk, binary_chunk) = asset::chunks(&source).unwrap();
        let mut json: Value = serde_json::from_slice(&source[json_chunk]).unwrap();
        json["skins"][0]["joints"] = json!([2, 1]);
        let mut binary = source[binary_chunk].to_vec();
        for vertex in 0..3 { binary[44 + vertex * 8..46 + vertex * 8].copy_from_slice(&1_u16.to_le_bytes()); }
        let mut header = serde_json::to_vec(&json).unwrap();
        header.resize(header.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes());
        bytes.extend(u32::try_from(28 + header.len() + binary.len()).unwrap().to_le_bytes());
        bytes.extend(u32::try_from(header.len()).unwrap().to_le_bytes()); bytes.extend(b"JSON"); bytes.extend(header);
        bytes.extend(u32::try_from(binary.len()).unwrap().to_le_bytes()); bytes.extend(b"BIN\0"); bytes.extend(binary);
        let cancel = AtomicBool::new(false);
        let before = asset::decode(Arc::new(GlbStructure::from_bytes(&source).unwrap()), &cancel).unwrap();
        let after = asset::decode(Arc::new(GlbStructure::from_bytes(&bytes).unwrap()), &cancel).unwrap();
        assert_ne!(before.surfaces[0].info.original[0].joints, after.surfaces[0].info.original[0].joints);
        assert!((before.as_ref() as &dyn WeightDocument).verify_source_geometry_and_weights(after.as_ref(), &cancel).is_ok());
    }
}
