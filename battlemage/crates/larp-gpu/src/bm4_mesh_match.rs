// SPDX-License-Identifier: GPL-3.0-or-later
impl super::State {
    pub(crate) fn bm4_indirect_mesh_matches(&self, target: &str) -> bool {
        self.pipeline != 0
            && crate::pipeline::host_pipeline(self.pipeline as super::This).is_some_and(|p| {
                !p.compute
                    && p.mesh
                    && p.stages.iter().any(|s| {
                        let name: &str = &s.shader.hash;
                        name == target
                    })
            })
    }
}
