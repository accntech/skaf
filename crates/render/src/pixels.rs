//! Store RGBA as a word-aligned buffer and share its bytes with the renderer.
use std::ops::Deref;

#[derive(Default, PartialEq, Eq, Clone)]
pub struct Pixels(Vec<u32>);
impl Pixels {
    pub(crate) fn zeroed(width: usize, height: usize) -> Option<Self> {
        #[cfg(test)]
        if allocation_probe::refuse(width, height) {
            return None;
        }
        let len = width.checked_mul(height)?;
        let mut words = Vec::new();
        words.try_reserve_exact(len).ok()?;
        words.resize(len, 0);
        Some(words.into())
    }
    pub fn into_words(self) -> Vec<u32> {
        let Self(data) = self;
        data
    }
    pub(crate) fn bytes_mut(&mut self) -> &mut [u8] {
        bytemuck::cast_slice_mut(self.0.as_mut_slice())
    }
    pub(crate) fn byte_capacity(&self) -> usize {
        self.0.capacity() * std::mem::size_of::<u32>()
    }
}
impl From<Vec<u32>> for Pixels {
    fn from(buffer: Vec<u32>) -> Self {
        Pixels(buffer)
    }
}
impl AsRef<[u8]> for Pixels {
    fn as_ref(&self) -> &[u8] {
        bytemuck::cast_slice(self.0.as_slice())
    }
}
impl Deref for Pixels {
    type Target = [u8];
    fn deref(&self) -> &Self::Target {
        self.as_ref()
    }
}
impl std::fmt::Debug for Pixels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Pixels").field(&format_args!("{} bytes", self.len())).finish()
    }
}
#[cfg(test)]
pub(crate) mod allocation_probe {
    use std::cell::Cell;

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub(crate) struct Attempts {
        pub calls: u8,
        pub first: Option<(usize, usize)>,
    }

    thread_local! {
        static ACTIVE: Cell<Option<Attempts>> = const { Cell::new(None) };
    }

    struct Reset;

    impl Drop for Reset {
        fn drop(&mut self) {
            ACTIVE.set(None);
        }
    }

    pub(crate) fn observe<T>(f: impl FnOnce() -> T) -> (T, Attempts) {
        assert!(ACTIVE.get().is_none(), "nested raster allocation probe");
        let _reset = Reset;
        ACTIVE.set(Some(Attempts::default()));
        let result = f();
        let attempts = ACTIVE.get().expect("active raster allocation probe");
        (result, attempts)
    }

    pub(super) fn refuse(width: usize, height: usize) -> bool {
        let Some(mut attempts) = ACTIVE.get() else { return false };
        attempts.calls = attempts.calls.checked_add(1).expect("bounded allocation probe calls");
        attempts.first.get_or_insert((width, height));
        ACTIVE.set(Some(attempts));
        true
    }

    #[test]
    fn raster_allocation_probe_restores_after_unwind() {
        let panic = std::panic::catch_unwind(|| {
            observe(|| {
                assert!(super::Pixels::zeroed(2, 3).is_none());
                panic!("intentional test-harness unwind outside rendering");
            });
        });
        assert!(panic.is_err());
        assert!(ACTIVE.get().is_none());
        assert_eq!(super::Pixels::zeroed(2, 3).expect("probe restored").len(), 24);
        let (pixels, attempts) = observe(|| super::Pixels::zeroed(3, 2));
        assert!(pixels.is_none());
        assert_eq!(attempts, Attempts { calls: 1, first: Some((3, 2)) });
        assert!(ACTIVE.get().is_none());
    }
}
