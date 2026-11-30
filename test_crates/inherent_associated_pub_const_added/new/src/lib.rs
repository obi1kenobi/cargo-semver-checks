#![no_std]

pub struct MyStruct;

impl MyStruct {
    // Existing public const (should not trigger)
    pub const EXISTING_CONST: i32 = 1;
    // New public const (should trigger)
    pub const MY_CONST: i32 = 42;
    // Private const (should not trigger)
    const PRIVATE_CONST: i32 = 99;
}

// Non-public struct with new const (should not trigger)
struct PrivateStruct;

impl PrivateStruct {
    pub const NEW_CONST: i32 = 100;
}

pub trait Limits {
    const LIMIT: usize;
}

impl Limits for MyStruct {
    const LIMIT: usize = 8;
}

impl MyStruct {
    // Callers can now use `MyStruct::LIMIT` without importing `Limits`.
    pub const LIMIT: usize = 8;

    // Making this existing constant public should not trigger the addition lint.
    pub const START: usize = 0;
}

pub struct Buffer<T>(T);

// Both impls renamed `BYTES` to `BYTE_WIDTH`. Report each removal
// and each addition at its own declaration.
impl Buffer<u8> {
    pub const BYTE_WIDTH: usize = 1;
}

impl Buffer<u16> {
    pub const BYTE_WIDTH: usize = 2;
}
