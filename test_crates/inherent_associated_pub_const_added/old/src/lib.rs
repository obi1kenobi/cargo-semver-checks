#![no_std]

pub struct MyStruct;

impl MyStruct {
    // Existing public const (should not trigger)
    pub const EXISTING_CONST: i32 = 1;
}

pub trait Limits {
    const LIMIT: usize;
}

impl Limits for MyStruct {
    const LIMIT: usize = 8;
}

impl MyStruct {
    const START: usize = 0;
}

pub struct Buffer<T>(T);

impl Buffer<u8> {
    pub const BYTES: usize = 1;
}

impl Buffer<u16> {
    pub const BYTES: usize = 2;
}
