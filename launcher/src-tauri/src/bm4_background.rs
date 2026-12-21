//! Experiment for the B580 + eight-core/16-thread host validated in QA.
//! Only idle D3D background workers of the launcher child are eligible.
//! The renderer, recording workers and system scheduler policy are untouched.

fn eligible(name: &str, priority: i32) -> bool {
    priority == -15
        && name
            .strip_prefix("D3D Background Thread ")
            .is_some_and(|s| s.len() == 1 && (b'0'..=b'7').contains(&s.as_bytes()[0]))
}

fn candidate_mask(available: usize, cores: &[usize]) -> Option<usize> {
    if cores.len() != 8 || available.count_ones() != 16 {
        return None;
    }
    let mut used = 0;
    for &core in cores {
        if core.count_ones() != 2 || core & used != 0 || core & available != core {
            return None;
        }
        used |= core;
    }
    cores.last().copied()
}

#[cfg(windows)]
mod native {
    use super::{candidate_mask, eligible};
    use std::mem::size_of;
    use windows::Win32::{
        Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree},
        System::{Diagnostics::ToolHelp::*, SystemInformation::*, Threading::*},
    };

    struct Owned(HANDLE);
    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: this wrapper owns one successful snapshot or thread handle.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    pub(crate) struct Group(Vec<(Owned, usize)>);
    impl Drop for Group {
        fn drop(&mut self) {
            for (thread, mask) in self.0.drain(..) {
                // SAFETY: the handle was kept open, preventing thread ID reuse.
                // A terminated thread no longer has an affinity to restore.
                unsafe {
                    let _ = SetThreadAffinityMask(thread.0, mask);
                }
            }
        }
    }

    fn layout(child: HANDLE) -> Option<(usize, usize)> {
        let mut allowed = 0;
        let mut system = 0;
        let mut bytes = 0;
        // SAFETY: all sizes are byte counts with a checked, aligned buffer.
        unsafe {
            GetProcessAffinityMask(child, &mut allowed, &mut system).ok()?;
            if allowed != system {
                return None;
            }
            let _ = GetLogicalProcessorInformation(None, &mut bytes);
            let item = size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION>();
            if bytes == 0 || bytes > 65536 || bytes as usize % item != 0 {
                return None;
            }
            let mut info =
                vec![SYSTEM_LOGICAL_PROCESSOR_INFORMATION::default(); bytes as usize / item];
            GetLogicalProcessorInformation(Some(info.as_mut_ptr()), &mut bytes).ok()?;
            let cores: Vec<_> = info
                .iter()
                .take(bytes as usize / item)
                .filter(|p| p.Relationship == RelationProcessorCore)
                .map(|p| p.ProcessorMask)
                .collect();
            Some((allowed, candidate_mask(allowed, &cores)?))
        }
    }

    fn matches(handle: HANDLE, pid: u32) -> Option<String> {
        // SAFETY: handle is open for querying. GetThreadDescription supplies a
        // null-terminated allocation owned by the caller on success.
        unsafe {
            if GetProcessIdOfThread(handle) != pid {
                return None;
            }
            let description = GetThreadDescription(handle).ok()?;
            if description.is_null() {
                return None;
            }
            let name = description.to_string();
            let _ = LocalFree(Some(HLOCAL(description.0.cast())));
            let name = name.ok()?;
            eligible(&name, GetThreadPriority(handle)).then_some(name)
        }
    }

    pub(crate) fn start(child: &std::process::Child) -> Option<Group> {
        use std::os::windows::io::AsRawHandle;
        let pid = child.id();
        let process = HANDLE(child.as_raw_handle());
        let (allowed, mask) = layout(process)?;
        let mut found = std::collections::BTreeMap::new();
        // SAFETY: the child is borrowed throughout enumeration. Each candidate
        // is checked against the live owner and description on its open handle.
        unsafe {
            if WaitForSingleObject(process, 0) != windows::Win32::Foundation::WAIT_TIMEOUT {
                return None;
            }
            let snapshot = Owned(CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).ok()?);
            let mut entry = THREADENTRY32 {
                dwSize: size_of::<THREADENTRY32>() as u32,
                ..Default::default()
            };
            Thread32First(snapshot.0, &mut entry).ok()?;
            loop {
                if entry.th32OwnerProcessID == pid
                    && let Ok(thread) = OpenThread(
                        THREAD_QUERY_LIMITED_INFORMATION | THREAD_SET_INFORMATION,
                        false,
                        entry.th32ThreadID,
                    )
                {
                    let owned = Owned(thread);
                    if let Some(name) = matches(thread, pid)
                        && found.insert(name, owned).is_some()
                    {
                        return None;
                    }
                }
                entry.dwSize = size_of::<THREADENTRY32>() as u32;
                if Thread32Next(snapshot.0, &mut entry).is_err() {
                    break;
                }
            }
            if found.len() != 8 {
                return None;
            }
            let mut group = Group(Vec::with_capacity(8));
            for (name, thread) in found {
                if matches(thread.0, pid)? != name {
                    return None;
                }
                let previous = SetThreadAffinityMask(thread.0, mask);
                if previous == 0 {
                    return None;
                }
                group.0.push((thread, previous));
                if previous != allowed {
                    return None;
                }
            }
            Some(group)
        }
    }
}

#[cfg(windows)]
pub(crate) use native::{Group, start};

#[derive(Default)]
pub(crate) struct Detect {
    card: bool,
    background: bool,
    pipelines_loaded: bool,
    early_attempted: bool,
    started: bool,
}

impl Detect {
    pub(crate) fn ready(&mut self, lower: &str) -> bool {
        if self.started {
            return false;
        }
        if lower.contains("host device: selected high-performance adapter") {
            self.card = lower.contains("b580 graphics") && lower.contains("vendor=0x8086");
            self.background = false;
            self.pipelines_loaded = false;
        }
        if lower.contains("host device: intel gpu on windows") {
            self.background = lower.contains("background_work_disabled=false");
        }
        if !self.card || !self.background {
            return false;
        }
        if lower.contains("pipelines: every queued one is made, the title gets its input") {
            self.pipelines_loaded = true;
        }
        if !self.early_attempted
            && self.pipelines_loaded
            && lower.contains("bm4 indirect warm status=ready ")
        {
            // Bounded warm-up has finished. Never constrain shader workers
            // during preload, or use a guessed startup delay.
            self.early_attempted = true;
            return true;
        }
        if lower.contains("xess: super resolution context initialized") {
            self.started = true;
            return true;
        }
        false
    }

    // An early probe may precede creation of all eight threads. The native
    // guard restores partial changes. Retain the ordinary XeSS fallback.
    pub(crate) fn applied(&mut self) {
        self.started = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bm4_guard_only_idle_named_d3d_threads() {
        for n in 0..8 {
            let name = format!("D3D Background Thread {n}");
            assert!(eligible(&name, -15));
            assert!(!eligible(&name, 0));
        }
        assert!(!eligible("D3D Background Thread 8", -15));
        assert!(!eligible("D3D Background Thread 00", -15));
        assert!(!eligible("Akito pipeline worker 0", -15));
    }

    #[test]
    fn bm4_same_topology_or_no_change() {
        let cores: Vec<_> = (0..8).map(|i| 3 << (i * 2)).collect();
        assert_eq!(candidate_mask(65535, &cores), Some(0xc000));
        assert!(candidate_mask(0x7fff, &cores).is_none());
        assert!(candidate_mask(65535, &cores[..7]).is_none());
        let mut wrong = cores.clone();
        wrong[7] = wrong[6];
        assert!(candidate_mask(65535, &wrong).is_none());
    }

    #[test]
    fn bm4_opening_waits_for_both_pipelines_and_keeps_one_fallback() {
        const CARD: &str =
            "host device: selected high-performance adapter b580 graphics vendor=0x8086";
        const HOST: &str = "host device: intel gpu on windows background_work_disabled=false";
        const QUEUE: &str =
            "pipelines: every queued one is made, the title gets its input made=84090";
        const WARM: &str = "bm4 indirect warm status=ready us=79000 budget_ms=125";
        const XESS: &str = "xess: super resolution context initialized";
        for success in [false, true] {
            let mut d = Detect::default();
            for line in [
                CARD,
                HOST,
                WARM,
                QUEUE,
                "bm4 indirect warm status=timeout us=125000",
            ] {
                assert!(!d.ready(line));
            }
            assert!(d.ready(WARM));
            if success {
                d.applied();
            }
            assert!(!d.ready(WARM));
            assert_eq!(d.ready(XESS), !success);
            assert!(!d.ready(XESS));
        }
        let mut other = Detect::default();
        for line in [
            CARD,
            HOST,
            QUEUE,
            "host device: selected high-performance adapter vendor=0x10de",
            HOST,
            WARM,
            XESS,
        ] {
            assert!(!other.ready(line));
        }
    }

    #[test]
    fn bm4_guard_requires_positive_evidence_at_xess_creation() {
        let mut d = Detect::default();
        let ready = "xess: super resolution context initialized";
        assert!(!d.ready(ready));
        assert!(!d.ready("host device: selected high-performance adapter adapter=intel b580 graphics vendor=0x8086"));
        assert!(!d.ready("host device: intel gpu on windows background_work_disabled=true"));
        assert!(!d.ready(ready));
        assert!(!d.ready("host device: intel gpu on windows background_work_disabled=false"));
        assert!(d.ready(ready));
        assert!(!d.ready(ready));
    }
}
