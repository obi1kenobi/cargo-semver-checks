#![no_std]

#[derive(Clone)]
pub struct DebugFoo;

#[derive(Clone)]
pub enum CopyBar {
    Var,
}

#[derive(PartialEq)]
pub struct EqFoo;

pub struct DefaultFoo;

// The following is not a semver issue: it's not breaking to replace
// a derived impl with a hand-impl of the same trait.

#[derive(PartialEq)]
pub struct ManualEqFoo;

impl Eq for ManualEqFoo {}

pub struct ManualDefaultFoo;

impl Default for ManualDefaultFoo {
    fn default() -> Self {
        Self
    }
}

pub trait Debug {}
