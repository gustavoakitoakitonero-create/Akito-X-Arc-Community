// SPDX-License-Identifier: GPL-3.0-or-later
// Write-generation approach: vanya890, larpcity/larp#6697 (de122a46).
// Local implementation also invalidates writes to the view and handles direct copies.
use super::{HostList, Named};
use crate::resource::HostTexture;
use std::sync::{Arc, atomic::Ordering};

#[derive(Default)]
pub(super) struct Contents {
    revision: u64,
    // The source is held by Named::_copy through list reset. Zero is never a source.
    from: usize,
    revision_copied: u64,
}

impl Contents {
    pub(super) fn wrote(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.from = 0;
    }
    fn matches(&self, from: usize, revision: u64) -> bool {
        self.from == from && self.revision_copied == revision
    }
    fn copied(&mut self, from: usize, revision: u64) {
        self.from = from;
        self.revision_copied = revision;
    }
}

impl HostList {
    // Recording-time observation only. Revisions have list scope. Never
    // report a missing origin as a matching generation or keep it alive.
    pub(crate) fn observed_alias(&self, to: &Arc<HostTexture>) -> Option<(u64, Option<(std::sync::Weak<HostTexture>, u64, u64)>)> {
        let named = self.named.try_lock().ok()?;
        let alias = &named.get(&(Arc::as_ptr(to) as usize))?.alias;
        let origin = if alias.from == 0 {
            None
        } else {
            let n = named.get(&alias.from)?;
            Some((Arc::downgrade(&n._copy), alias.revision_copied, n.alias.revision))
        };
        Some((alias.revision, origin))
    }

    // Writes outside uses() (barriers and depth twins) also invalidate a
    // draw's cached read. Do not change the last actual use or its state.
    pub(super) fn mark_content_write(&self, n: &mut Named) {
        n.write = true;
        n.alias.wrote();
        if n.last == super::TEXTURE_READ {
            self.texture_writes.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Called after uses(source, COPY_SOURCE). A plain read never consumes a write.
    pub(crate) fn alias_pending(
        &self,
        to: &Arc<HostTexture>,
        from: &Arc<HostTexture>,
    ) -> Option<u64> {
        let named = self.named.lock().unwrap_or_else(|e| e.into_inner());
        let source = Arc::as_ptr(from) as usize;
        // Missing tracking must force a copy, never a cache hit.
        let Some(n) = named.get(&source) else {
            return Some(0);
        };
        let revision = n.alias.revision;
        let hit = named
            .get(&(Arc::as_ptr(to) as usize))
            .is_some_and(|n| n.alias.matches(source, revision));
        (!hit).then_some(revision)
    }

    /// Publish only once the complete copy was recorded. Never hold named
    /// across a D3D12 call or claim a revision newer than the one inspected.
    pub(crate) fn alias_recorded(
        &self,
        to: &Arc<HostTexture>,
        from: &Arc<HostTexture>,
        revision: u64,
    ) {
        let mut named = self.named.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = named.get_mut(&(Arc::as_ptr(to) as usize)) {
            n.alias.copied(Arc::as_ptr(from) as usize, revision);
        }
    }
}

#[test]
fn arc_alias_generation_and_identity() {
    let mut src = Contents::default();
    let mut dst = Contents::default();
    assert!(!dst.matches(1, 0));
    dst.copied(1, src.revision);
    assert!(dst.matches(1, 0));
    assert!(!dst.matches(2, 0));
    src.wrote();
    src.wrote();
    assert!(!dst.matches(1, src.revision));
    dst.copied(1, src.revision);
    dst.wrote();
    assert!(!dst.matches(1, src.revision));
}
