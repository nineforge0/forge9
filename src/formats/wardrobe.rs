//! Wardrobe catalog: maps drawables to their texture options (face, clothing, etc.)
//! Found in PSIN blocks of .zmt entries in top-level archives.
// ponytail: scans variation records instead of walking the wardrobe root's pointer tree
// (root struct 0x8dcb4cf5); add the tree walk if per-outfit grouping is needed.

use anyhow::Result;
use std::collections::HashMap;

pub const WARDROBE_STRUCT: u32 = 0x8dcb_4cf5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureBinding {
    pub variation: u32,
    pub diffuse: u64,
    pub normal: u64,
    pub extra: u64,
}

#[derive(Debug, Clone)]
pub struct WardrobeEntry {
    pub part_id: u64,
    pub bindings: Vec<TextureBinding>,
}

/// Parse a PSIN payload and extract all texture bindings grouped by part id.
/// Returns None if no variation records are found.
pub fn parse(psin: &[u8]) -> Result<Option<HashMap<u64, WardrobeEntry>>> {
    let variations = super::pedmeta::variations(psin)?;
    if variations.is_empty() { return Ok(None); }
    let mut map: HashMap<u64, WardrobeEntry> = HashMap::new();
    for v in &variations {
        map.entry(v.part).or_insert_with(|| WardrobeEntry { part_id: v.part, bindings: Vec::new() })
            .bindings.push(TextureBinding { variation: v.variation, diffuse: v.diffuse, normal: v.normal, extra: v.extra });
    }
    Ok(Some(map))
}

/// The binding whose normal key matches `bump_key` (and has a diffuse texture).
pub fn resolve_textures(wardrobe: &HashMap<u64, WardrobeEntry>, bump_key: u64) -> Option<&TextureBinding> {
    wardrobe.values().find_map(|e| e.bindings.iter().find(|b| b.normal == bump_key && b.diffuse != 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(records: &[(u32, u64, u64, u64, u64)]) -> Vec<u8> {
        let mut data = vec![0u8; records.len() * 184];
        for (i, &(var, part, d, n, x)) in records.iter().enumerate() {
            let at = i * 184;
            data[at..at + 4].copy_from_slice(&var.to_le_bytes());
            for (o, v) in [(8, part), (16, d), (24, n), (32, x)] {
                data[at + o..at + o + 8].copy_from_slice(&v.to_le_bytes());
            }
        }
        let mut p = b"PSIN\0\0\0\0".to_vec();
        p.extend(0x37e5_2277u32.to_le_bytes());
        p.extend((data.len() as u32).to_le_bytes());
        p.extend([0xaa; 8]);
        p.extend([0x70; 8]);
        p.resize(p.len().next_multiple_of(16), 0x80);
        p.extend(data);
        p
    }

    #[test]
    fn groups_by_part_and_resolves_normal() {
        let m = parse(&payload(&[(1, 10, 100, 200, 0), (2, 10, 101, 201, 0), (3, 11, 102, 202, 5)])).unwrap().unwrap();
        assert_eq!(m.len(), 2);
        assert_eq!(m[&10].bindings.len(), 2);
        assert_eq!(resolve_textures(&m, 202).unwrap().diffuse, 102);
        assert!(resolve_textures(&m, 999).is_none());
        let mut other = payload(&[(1, 0, 0, 0, 0)]); // zero part id is skipped
        other.extend([0; 16]);
        assert!(parse(&other).unwrap().is_none());
    }
}
