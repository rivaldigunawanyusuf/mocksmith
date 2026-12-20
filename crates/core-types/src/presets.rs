//! Built-in presets: validated blueprints with realistic fixture data.

use serde::Serialize;

use crate::ProjectBlueprint;

const PRESET_FILES: [(&str, &str); 3] = [
    ("ecommerce", include_str!("../presets/ecommerce.json")),
    ("pos", include_str!("../presets/pos.json")),
    ("booking", include_str!("../presets/booking.json")),
];

pub const PRESET_SLUGS: [&str; 3] = ["ecommerce", "pos", "booking"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PresetSummary {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub resources: usize,
    pub endpoints: usize,
}

/// Maps canonical slugs and the longer descriptive aliases to a canonical slug.
pub fn resolve_preset_slug(slug: &str) -> Option<&'static str> {
    match slug.trim().to_ascii_lowercase().as_str() {
        "ecommerce" | "ecommerce-storefront" => Some("ecommerce"),
        "pos" | "pos-cashier" => Some("pos"),
        "booking" | "court-booking" => Some("booking"),
        _ => None,
    }
}

/// Loads and deserializes a preset by canonical slug or alias.
pub fn load_preset(slug: &str) -> Option<ProjectBlueprint> {
    let canonical = resolve_preset_slug(slug)?;
    let (_, raw) = PRESET_FILES.iter().find(|(name, _)| *name == canonical)?;
    serde_json::from_str(raw).ok()
}

/// Summaries for `GET /api/presets`, in stable slug order.
pub fn list_presets() -> Vec<PresetSummary> {
    PRESET_SLUGS
        .iter()
        .filter_map(|slug| {
            let blueprint = load_preset(slug)?;
            Some(PresetSummary {
                slug: (*slug).to_owned(),
                name: blueprint.name.clone(),
                description: blueprint.description.clone().unwrap_or_default(),
                resources: blueprint.resources.len(),
                endpoints: blueprint.endpoints.len(),
            })
        })
        .collect()
}
