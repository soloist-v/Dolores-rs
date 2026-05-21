pub mod default {
    pub mod value {
        use std::ops::{Index, IndexMut};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, RwLock};

        pub fn make_value<T: Clone + Default, const N: usize>(
        ) -> (ValueWriter<T, N>, ValueReader<T, N>) {
            assert!(
                N > 0,
                "lockfree value buffer must contain at least one slot"
            );

            let inner = Arc::new(Inner {
                slots: std::array::from_fn(|_| RwLock::new(T::default())),
                current: AtomicUsize::new(0),
                version: AtomicUsize::new(0),
            });

            (
                ValueWriter {
                    scratch: std::array::from_fn(|_| T::default()),
                    inner: inner.clone(),
                    cursor: 0,
                },
                ValueReader {
                    inner,
                    seen_version: AtomicUsize::new(usize::MAX),
                },
            )
        }

        struct Inner<T, const N: usize> {
            slots: [RwLock<T>; N],
            current: AtomicUsize,
            version: AtomicUsize,
        }

        pub struct ValueWriter<T, const N: usize> {
            scratch: [T; N],
            inner: Arc<Inner<T, N>>,
            cursor: usize,
        }

        impl<T: Clone, const N: usize> ValueWriter<T, N> {
            pub fn size(&self) -> usize {
                N
            }

            pub fn next_idx_safe(&mut self) -> usize {
                self.cursor = (self.inner.current.load(Ordering::Acquire) + 1) % N;
                self.cursor
            }

            pub fn set_next_idx(&mut self, idx: usize) {
                let idx = idx % N;
                if let Ok(mut slot) = self.inner.slots[idx].write() {
                    *slot = self.scratch[idx].clone();
                    self.inner.current.store(idx, Ordering::Release);
                    self.inner.version.fetch_add(1, Ordering::AcqRel);
                }
            }
        }

        impl<T, const N: usize> Index<usize> for ValueWriter<T, N> {
            type Output = T;

            fn index(&self, index: usize) -> &Self::Output {
                &self.scratch[index]
            }
        }

        impl<T, const N: usize> IndexMut<usize> for ValueWriter<T, N> {
            fn index_mut(&mut self, index: usize) -> &mut Self::Output {
                &mut self.scratch[index]
            }
        }

        pub struct ValueReader<T, const N: usize> {
            inner: Arc<Inner<T, N>>,
            seen_version: AtomicUsize,
        }

        impl<T: Clone, const N: usize> ValueReader<T, N> {
            pub fn changed(&self) -> bool {
                self.inner.version.load(Ordering::Acquire)
                    != self.seen_version.load(Ordering::Acquire)
            }

            pub fn get_last_ref(&self) -> Result<T, ()> {
                let idx = self.inner.current.load(Ordering::Acquire);
                let value = self.inner.slots[idx].read().map_err(|_| ())?.clone();
                let version = self.inner.version.load(Ordering::Acquire);
                self.seen_version.store(version, Ordering::Release);
                Ok(value)
            }
        }
    }
}
