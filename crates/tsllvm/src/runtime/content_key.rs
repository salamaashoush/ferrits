//! Content identities for the independently cached runtime partitions.
//! Shared by the pack builder and its unit tests.
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;

#[derive(Default)]
pub struct ContentKeys {
    native: DefaultHasher,
    vendor: DefaultHasher,
}

impl ContentKeys {
    // Project sources can include vendor headers, so the native partition
    // depends on all runtime input. Vendor sources do not include ours.
    pub fn add_runtime_source(&mut self, path: &Path, bytes: &[u8]) {
        path.hash(&mut self.native);
        bytes.hash(&mut self.native);
        if path.starts_with("vendor") {
            path.hash(&mut self.vendor);
            bytes.hash(&mut self.vendor);
        }
    }

    pub fn finish(self) -> (u64, u64) {
        (self.native.finish(), self.vendor.finish())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(project: &[u8], vendor: &[u8]) -> (u64, u64) {
        let mut keys = ContentKeys::default();
        keys.add_runtime_source(Path::new("core.c"), project);
        keys.add_runtime_source(Path::new("vendor/library/header.h"), vendor);
        keys.finish()
    }

    #[test]
    fn project_edits_preserve_vendor_objects() {
        let before = keys(b"old project", b"vendor");
        let after = keys(b"new project", b"vendor");
        assert_ne!(before.0, after.0);
        assert_eq!(before.1, after.1);
    }

    #[test]
    fn vendor_header_edits_invalidate_both_partitions() {
        let before = keys(b"project", b"old header");
        let after = keys(b"project", b"new header");
        assert_ne!(before.0, after.0);
        assert_ne!(before.1, after.1);
    }
}
