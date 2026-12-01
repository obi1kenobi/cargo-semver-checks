#![no_std]

pub struct Example;

pub struct Reader<T>(T);

mod mode {
    pub(crate) struct Internal;
    pub struct Inferred;
}

pub fn reader() -> Reader<mode::Inferred> {
    Reader(mode::Inferred)
}

impl Reader<mode::Inferred> {
    pub fn get_inferred(&self) {}

    pub const CAPACITY: usize = 8;
}

impl Reader<mode::Internal> {
    pub fn get_internal(&self) {}

    pub const INTERNAL_CAPACITY: usize = 8;

    // `reader().read_inferred()` fails because `reader()` still returns `Reader<Inferred>`.
    // `Reader::LIMIT` now infers `Internal` and fails the privacy check.
    pub fn read_inferred(&self) {}

    pub const LIMIT: usize = 8;
}
