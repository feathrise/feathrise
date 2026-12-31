//! 普通作者验收的状态、当前范围与动作身份；历史RPG报告不作为本轮依据。

#[cfg(feature = "validation")]
use bevy::prelude::Entity;
use serde::Serialize;
#[cfg(feature = "validation")]
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Domain {
    Surface,
}

#[cfg(feature = "validation")]
impl Domain {
    pub(super) const ALL: [Self; 1] = [Self::Surface];
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Surface => "地表",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct PresetProof {
    pub(super) domain: Domain,
    pub(super) stable_id: String,
    pub(super) name_before: String,
    pub(super) name_after: String,
    pub(super) tile_meters_before: f32,
    pub(super) tile_meters_after: f32,
    pub(super) tile_meters_enlarged: Option<f32>,
    pub(super) tile_meters_shrunk: Option<f32>,
    pub(super) tile_scrub_sensitivity: Option<f32>,
    pub(super) expected_name: Option<String>,
    pub(super) catalog_hash_before: String,
    pub(super) catalog_hash_after: String,
    pub(super) author_revision_before: u64,
    pub(super) author_revision_after: u64,
    pub(super) original_text_field_used: bool,
    pub(super) original_save_button_used: bool,
    pub(super) write_confirmed: bool,
    pub(super) tab_closed: bool,
}

#[cfg(feature = "validation")]
impl PresetProof {
    pub(super) fn baseline(domain: Domain, fact: CatalogFact, expected_name: Option<String>) -> Self {
        Self {
            domain,
            stable_id: fact.id,
            name_before: fact.name.clone(),
            name_after: fact.name,
            tile_meters_before: fact.tile_meters,
            tile_meters_after: fact.tile_meters,
            tile_meters_enlarged: None,
            tile_meters_shrunk: None,
            tile_scrub_sensitivity: None,
            expected_name,
            catalog_hash_before: fact.hash.clone(),
            catalog_hash_after: fact.hash,
            author_revision_before: 0,
            author_revision_after: 0,
            original_text_field_used: false,
            original_save_button_used: false,
            write_confirmed: false,
            tab_closed: false,
        }
    }
}

#[cfg(feature = "validation")]
#[derive(Clone, Debug, Serialize)]
pub(crate) struct AuthoringReport {
    pub(super) schema: u32,
    pub(super) scope: &'static str,
    pub(super) mode: &'static str,
    pub(super) project_root: PathBuf,
    pub(super) asset_root: PathBuf,
    pub(crate) complete: bool,
    pub(crate) error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) brush_radius_before: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) brush_radius_after: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) surface_layer_startup: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) layout_captures: Vec<super::layout::LayoutProof>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) preview_repeats_during_enlarge: Option<f32>,
    pub(super) presets: Vec<PresetProof>,
}

#[cfg(feature = "validation")]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Phase {
    Waiting,
    OpenSculptModule,
    OpenSurfaceBrush,
    WaitSurfaceLayers,
    SelectSurfaceTreeLayer,
    WaitBrushField,
    WaitBrushRadius,
    Select,
    Open,
    WaitOpen,
    WaitEnlarge,
    WaitShrink,
    WaitSensitivity,
    WaitTileFocus,
    WaitTextureScale,
    Text,
    WaitBuffer,
    WaitCommit,
    Save,
    WaitSave,
    Close,
    WaitClose,
    WaitSurfacePaint,
    Complete,
    Failed,
}

#[cfg(feature = "validation")]
pub(crate) struct Pulse {
    pub(super) entity: Entity,
    pub(super) synthetic: bool,
}

pub(super) struct CatalogFact {
    pub id: String,
    pub name: String,
    pub tile_meters: f32,
    pub hash: String,
}
pub(super) struct TabFact {
    #[cfg(feature = "validation")]
    pub id: u64,
    pub name: String,
    pub tile_meters: f32,
    pub hash: String,
    pub revision: u64,
    pub dirty: bool,
    pub writing: bool,
}
