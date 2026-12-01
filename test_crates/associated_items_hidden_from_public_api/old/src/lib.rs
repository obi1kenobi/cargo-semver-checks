#![no_std]

pub struct Example;

impl Example {
    #[doc(hidden)]
    pub fn directly_hidden_fn() {}

    #[doc(hidden)]
    pub const DIRECTLY_HIDDEN_CONST: i64 = 42;
}

#[doc(hidden)]
impl Example {
    pub fn impl_hidden_fn() {}

    pub const IMPL_HIDDEN_CONST: i64 = 42;
}

pub struct Reader<T>(T);

mod mode {
    pub(crate) struct Internal;
    pub struct Inferred;
}

pub fn reader() -> Reader<mode::Inferred> {
    Reader(mode::Inferred)
}

// Downstream callers can use `reader().read_inferred()` even though they cannot
// name `Inferred`. They can also use `Reader::LIMIT` because its unique name
// lets Rust infer the type argument.
impl Reader<mode::Inferred> {
    pub fn read_inferred(&self) {}

    pub const LIMIT: usize = 8;
}

impl Reader<mode::Internal> {
    pub fn read_internal(&self) {}

    pub const INTERNAL_LIMIT: usize = 8;
}
