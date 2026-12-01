//! The project's tags and layer names (Edit > Project Settings > Tags and Layers). Entities
//! keep a tag by name and a layer by number (see [`crate::components::Tag`] and
//! [`crate::components::Layer`]); this is what the editor offers and what scripts look names
//! up in.

use serde::{Deserialize, Serialize};

use crate::components::{LAYERS, UNTAGGED};

/// Tags every project has.
pub const BUILT_IN_TAGS: [&str; 7] = [
    UNTAGGED,
    "Respawn",
    "Finish",
    "EditorOnly",
    "MainCamera",
    "Player",
    "GameController",
];

/// Layers 0–7 are the engine's; 8–31 are the project's to name.
pub const FIRST_USER_LAYER: usize = 8;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TagsAndLayers {
    /// The project's own tags, after the built-in ones.
    pub tags: Vec<String>,
    /// The 32 layers' names; empty: unused.
    pub layers: Vec<String>,
}

impl Default for TagsAndLayers {
    fn default() -> Self {
        let mut layers = vec![String::new(); LAYERS];
        for (i, name) in [
            (0, "Default"),
            (1, "TransparentFX"),
            (2, "Ignore Raycast"),
            (4, "Water"),
            (5, "UI"),
        ] {
            layers[i] = name.to_owned();
        }
        TagsAndLayers {
            tags: Vec::new(),
            layers,
        }
    }
}

impl TagsAndLayers {
    /// The built-in tags, then the project's.
    pub fn all_tags(&self) -> Vec<String> {
        let mut out: Vec<String> = BUILT_IN_TAGS.iter().map(|t| (*t).to_owned()).collect();
        for t in &self.tags {
            if !t.is_empty() && !out.contains(t) {
                out.push(t.clone());
            }
        }
        out
    }

    /// Adds `tag` if it's new and not blank. Returns whether it did.
    pub fn add_tag(&mut self, tag: &str) -> bool {
        let tag = tag.trim();
        if tag.is_empty() || self.all_tags().iter().any(|t| t == tag) {
            return false;
        }
        self.tags.push(tag.to_owned());
        true
    }

    /// Layer `i`'s name: its own, or "Layer i" if unnamed.
    pub fn layer_name(&self, i: usize) -> String {
        match self.layers.get(i) {
            Some(n) if !n.is_empty() => n.clone(),
            _ => format!("Layer {i}"),
        }
    }

    /// The layer named `name` (case matters), if any.
    pub fn layer_index(&self, name: &str) -> Option<u8> {
        self.layers
            .iter()
            .position(|n| !n.is_empty() && n == name)
            .map(|i| i as u8)
    }

    /// The named layers, as (index, name): what a layer dropdown offers.
    pub fn named_layers(&self) -> Vec<(u8, String)> {
        self.layers
            .iter()
            .enumerate()
            .filter(|(_, n)| !n.is_empty())
            .map(|(i, n)| (i as u8, n.clone()))
            .collect()
    }

    /// What [`Self::normalized`] would drop from these names: layers 0–7 given names of
    /// their own (they're the engine's), as warnings.
    pub fn dropped(&self) -> Vec<String> {
        let defaults = TagsAndLayers::default();
        self.layers
            .iter()
            .take(FIRST_USER_LAYER)
            .enumerate()
            .filter(|(i, n)| !n.is_empty() && **n != defaults.layers[*i])
            .map(|(i, n)| {
                format!(
                    "layer {i} can't be named {n:?}: layers 0–{} are the engine's; name yours                      from {FIRST_USER_LAYER} on",
                    FIRST_USER_LAYER - 1
                )
            })
            .collect()
    }

    /// Always 32 names, whatever the file had.
    pub fn normalized(mut self) -> Self {
        self.layers.resize(LAYERS, String::new());
        let defaults = TagsAndLayers::default();
        for i in 0..FIRST_USER_LAYER {
            self.layers[i].clone_from(&defaults.layers[i]);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_and_layers_have_their_defaults_and_names() {
        let mut t = TagsAndLayers::default();
        assert_eq!(t.all_tags()[0], "Untagged");
        assert!(t.add_tag(" Enemy "));
        assert!(!t.add_tag("Enemy") && !t.add_tag("Player") && !t.add_tag(""));
        assert_eq!(t.all_tags().last().map(String::as_str), Some("Enemy"));
        assert_eq!(t.layer_name(4), "Water");
        assert_eq!(t.layer_name(9), "Layer 9");
        t.layers[9] = "Enemies".into();
        assert_eq!(t.layer_index("Enemies"), Some(9));
        assert_eq!(t.layer_index("Nope"), None);
        assert!(t.named_layers().contains(&(9, "Enemies".to_owned())));
        // A file with fewer layers, or renamed built-in ones, is put right.
        let odd = TagsAndLayers {
            tags: vec![],
            layers: vec!["Mine".into()],
        }
        .normalized();
        assert_eq!(odd.layers.len(), 32);
        assert_eq!(odd.layer_name(0), "Default");
        // Which is said, not silent.
        let mut named = TagsAndLayers::default();
        named.layers[6] = "Vehicles".into();
        let dropped = named.dropped();
        assert_eq!(dropped.len(), 1);
        assert!(
            dropped[0].contains("layer 6") && dropped[0].contains("from 8"),
            "{dropped:?}"
        );
        assert!(TagsAndLayers::default().dropped().is_empty());
    }
}
