#![no_std]
// Rustdoc fixtures also run on Rust versions predating
// stabilization of C-variadic definitions in Rust 1.99.
// TODO: Remove the feature gate and stable_features allowance when Rust 1.99 is the MSRV.
#![feature(c_variadic)]
#![allow(stable_features)]

use default_methods::Defaults;

pub struct UsesDefault;
pub struct InherentWins;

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

impl UsesDefault {
    pub fn read<T, const N: usize>(&self, _: u8) {}
    pub unsafe fn write<T, const N: usize>(&self) {}
    pub unsafe extern "C" fn fixed(_: i32) {}
    pub unsafe extern "C" fn variadic(_: i32, _: ...) {}
}

impl InherentWins {
    pub fn read<T, const N: usize>(&self, _: u8) {}
    pub unsafe fn write<T, const N: usize>(&self) {}
    pub unsafe extern "C" fn fixed(_: i32) {}
    pub unsafe extern "C" fn variadic(_: i32, _: ...) {}
}
