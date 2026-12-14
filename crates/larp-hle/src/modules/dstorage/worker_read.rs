// SPDX-License-Identifier: GPL-3.0-or-later
//! One private file staging area per worker. No shared allocator, no changes
//! to the lifetime of a request or its destination. Never expose an old tail.
use std::borrow::Cow;

const LIMIT: usize = 256 << 10;
pub(super) struct WorkerRead(Option<Vec<u8>>);

impl WorkerRead {
    pub(super) fn new(reuse: bool) -> Self {
        Self(reuse.then(Vec::new))
    }

    /// The file reader must report success only after filling the entire
    /// slice. A short read is an error in read_from, before any publication.
    pub(super) fn load<E>(
        &mut self,
        n: usize,
        read_exact: impl FnOnce(&mut [u8]) -> Result<(), E>,
    ) -> Result<Cow<'_, [u8]>, E> {
        if let Some(buf) = &mut self.0
            && n <= LIMIT
        {
            if buf.len() < n {
                buf.reserve_exact(n - buf.len());
                buf.resize(n, 0);
            }
            read_exact(&mut buf[..n])?;
            return Ok(Cow::Borrowed(&buf[..n]));
        }
        let mut buf = vec![0; n];
        read_exact(&mut buf)?;
        Ok(Cow::Owned(buf))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_read_short_error_and_size_changes() {
        let mut worker = WorkerRead::new(true);
        let first = worker
            .load(65536, |b| {
                b.fill(17);
                Ok::<_, ()>(())
            })
            .unwrap()
            .as_ptr();
        assert_eq!(
            worker.load(32, |b| {
                b[..5].fill(3);
                Err("short")
            }),
            Err("short")
        );
        let next = worker
            .load(13, |b| {
                b.fill(23);
                Ok::<_, ()>(())
            })
            .unwrap();
        assert_eq!(next.as_ptr(), first);
        assert_eq!(&*next, &[23; 13]);
        assert!(worker.load(0, |_| Ok::<_, ()>(())).unwrap().is_empty());
        assert!(matches!(
            worker.load(LIMIT + 1, |b| {
                b.fill(8);
                Ok::<_, ()>(())
            }),
            Ok(Cow::Owned(_))
        ));
        assert_eq!(worker.0.as_ref().unwrap().capacity(), 65536);
        let mut other = WorkerRead::new(true);
        let separate = other
            .load(LIMIT, |b| {
                b.fill(9);
                Ok::<_, ()>(())
            })
            .unwrap();
        assert_ne!(separate.as_ptr(), first);
        assert_eq!(other.0.unwrap().capacity(), LIMIT);
        assert!(matches!(
            WorkerRead::new(false).load(1, |b| {
                b.fill(1);
                Ok::<_, ()>(())
            }),
            Ok(Cow::Owned(_))
        ));
    }
}
