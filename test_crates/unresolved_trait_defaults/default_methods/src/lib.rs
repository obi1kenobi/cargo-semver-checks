#![no_std]
// Rustdoc fixtures also run on Rust versions predating
// stabilization of C-variadic definitions in Rust 1.99.
// TODO: Remove the feature gate and stable_features allowance when Rust 1.99 is the MSRV.
#![feature(c_variadic)]
#![allow(stable_features)]

pub trait Defaults {
    fn read<T, const N: usize>(&self, _: u8) {}
    unsafe fn write<T, const N: usize>(&self) {}
    unsafe extern "C" fn fixed(_: i32) {}
    unsafe extern "C" fn variadic(_: i32, _: ...) {}
}
