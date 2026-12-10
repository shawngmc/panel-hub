//! Static files the hub serves to panels, such as background images. Loaded
//! once at startup; the ETag is a hash of the bytes, so unchanged files keep
//! their ETag across restarts.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Context;
use sha2::{Digest, Sha256};

use crate::config::AssetSpec;

pub struct Asset {
    pub content_type: String,
    /// Hex SHA-256 of the bytes, without quotes.
    pub etag: String,
    pub bytes: Arc<[u8]>,
}

#[derive(Default)]
pub struct AssetStore {
    assets: HashMap<String, Asset>,
}

impl AssetStore {
    /// Read every configured file. Fails if any file is missing or unreadable,
    /// so a bad deployment stops at startup instead of serving broken assets.
    pub fn load(specs: &[AssetSpec]) -> anyhow::Result<Self> {
        let mut assets = HashMap::new();
        for spec in specs {
            let bytes = std::fs::read(&spec.path).with_context(|| {
                format!("reading asset {} from {}", spec.id, spec.path.display())
            })?;
            let etag = format!("{:x}", Sha256::digest(&bytes));
            assets.insert(
                spec.id.clone(),
                Asset {
                    content_type: spec.content_type.clone(),
                    etag,
                    bytes: bytes.into(),
                },
            );
        }
        Ok(Self { assets })
    }

    /// IDs the view validator may reference.
    pub fn ids(&self) -> Vec<&str> {
        self.assets.keys().map(String::as_str).collect()
    }

    pub fn get(&self, id: &str) -> Option<&Asset> {
        self.assets.get(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn loads_bytes_with_content_hash_etag() {
        let dir = std::env::temp_dir().join(format!("panel-hub-assets-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path: PathBuf = dir.join("wall.png");
        std::fs::write(&path, b"abc").unwrap();

        let store = AssetStore::load(&[AssetSpec {
            id: "wall".into(),
            path: path.clone(),
            content_type: "image/png".into(),
        }])
        .unwrap();
        let asset = store.get("wall").expect("loaded");
        assert_eq!(&*asset.bytes, b"abc");
        assert_eq!(asset.content_type, "image/png");
        // sha256("abc")
        assert_eq!(
            asset.etag,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(store.ids(), vec!["wall"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_file_fails_at_load() {
        let err = AssetStore::load(&[AssetSpec {
            id: "wall".into(),
            path: PathBuf::from("/nonexistent/panel-hub/wall.png"),
            content_type: "image/png".into(),
        }]);
        assert!(err.is_err());
    }
}
