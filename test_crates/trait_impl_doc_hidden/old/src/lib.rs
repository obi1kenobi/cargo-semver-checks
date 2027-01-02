#![no_std]

// Pins down the current behavior of lints when a trait impl is `#[doc(hidden)]`.
// See https://github.com/obi1kenobi/cargo-semver-checks/issues/762

pub trait LocalTrait {
    fn f(&self);
}

// Case 1: a `#[doc(hidden)]` impl of a prelude trait is removed.
// The impl was not public API, but downstream code could still rely on it
// indirectly, e.g. `for x in HiddenIterImplRemoved {}`.
pub struct HiddenIterImplRemoved;

#[doc(hidden)]
impl Iterator for HiddenIterImplRemoved {
    type Item = i64;

    fn next(&mut self) -> Option<Self::Item> {
        None
    }
}

// Case 2: a `#[doc(hidden)]` impl of a crate-local trait is removed.
// The trait itself stays.
pub struct HiddenLocalImplRemoved;

#[doc(hidden)]
impl LocalTrait for HiddenLocalImplRemoved {
    fn f(&self) {}
}

// Case 3: a hand-written `#[doc(hidden)]` impl of a derivable trait is removed.
// `derive_trait_impl_removed` only looks at `#[automatically_derived]` impls.
pub struct HiddenDebugImplRemoved;

#[doc(hidden)]
impl core::fmt::Debug for HiddenDebugImplRemoved {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("HiddenDebugImplRemoved")
    }
}

// Case 4: a `#[doc(hidden)]` impl of an auto trait is removed.
// The raw pointer makes the type `!Send` unless it is implemented explicitly.
pub struct HiddenSendImplRemoved(pub *const u8);

#[doc(hidden)]
unsafe impl Send for HiddenSendImplRemoved {}

// Case 5: a public impl becomes `#[doc(hidden)]` (it stops being public API).
pub struct IterImplBecomesHidden;

impl Iterator for IterImplBecomesHidden {
    type Item = i64;

    fn next(&mut self) -> Option<Self::Item> {
        None
    }
}

// Case 6 (control): a `#[doc(hidden)]` impl that does not change.
// Nothing should be reported for it.
pub struct HiddenLocalImplUnchanged;

#[doc(hidden)]
impl LocalTrait for HiddenLocalImplUnchanged {
    fn f(&self) {}
}
