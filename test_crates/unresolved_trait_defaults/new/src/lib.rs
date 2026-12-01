#![no_std]
// Rustdoc fixtures also run on Rust versions predating
// stabilization of C-variadic definitions in Rust 1.99.
// TODO: Remove the feature gate and stable_features allowance when Rust 1.99 is the MSRV.
#![feature(c_variadic)]
#![allow(stable_features)]

use default_methods::Defaults;

pub struct UsesDefault;
pub struct InherentWins;

// `value.read::<u8, 1>(0)` on `UsesDefault` still works with only `Defaults` in scope.
// Comparing the removed methods with `Other` alone would report false positives.
impl Defaults for UsesDefault {}
impl Defaults for InherentWins {}

pub trait Other {
    unsafe fn read<const N: usize, T>(&self) {}
    fn write(&self) {}
    unsafe extern "C" fn fixed(_: i32, _: ...) {}
    unsafe extern "C" fn variadic(_: i32) {}
}

impl Other for UsesDefault {}
impl Other for InherentWins {}

// `InherentWins::read::<u8, 1>(&value, 0)` still selects the inherent method and now fails.
// Report the signature changes because these methods take precedence over `Defaults`.
impl InherentWins {
    pub unsafe fn read<const N: usize, T>(&self) {}
    pub fn write(&self) {}
    pub unsafe extern "C" fn fixed(_: i32, _: ...) {}
    pub unsafe extern "C" fn variadic(_: i32) {}
}
