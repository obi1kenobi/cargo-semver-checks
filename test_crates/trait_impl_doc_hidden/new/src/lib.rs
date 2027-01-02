#![no_std]

// Pins down the current behavior of lints when a trait impl is `#[doc(hidden)]`.
// See https://github.com/obi1kenobi/cargo-semver-checks/issues/762

pub trait LocalTrait {
    fn f(&self);
}

// Case 1: the hidden `Iterator` impl is removed.
pub struct HiddenIterImplRemoved;

// Case 2: the hidden `LocalTrait` impl is removed.
pub struct HiddenLocalImplRemoved;

// Case 3: the hidden hand-written `Debug` impl is removed.
pub struct HiddenDebugImplRemoved;

// Case 4: the hidden `Send` impl is removed, so the type is no longer `Send`.
pub struct HiddenSendImplRemoved(pub *const u8);

// Case 5: the public impl is now `#[doc(hidden)]`.
pub struct IterImplBecomesHidden;

#[doc(hidden)]
impl Iterator for IterImplBecomesHidden {
    type Item = i64;

    fn next(&mut self) -> Option<Self::Item> {
        None
    }
}

// Case 6 (control): unchanged.
pub struct HiddenLocalImplUnchanged;

#[doc(hidden)]
impl LocalTrait for HiddenLocalImplUnchanged {
    fn f(&self) {}
}
