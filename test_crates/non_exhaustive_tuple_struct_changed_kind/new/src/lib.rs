#![no_std]

// ---- Should be reported ----

#[non_exhaustive]
pub struct BecomesPlain {
    pub a: i32,
    pub b: usize,
}

#[non_exhaustive]
pub struct BecomesUnit;

// Only one pub field is enough.
#[non_exhaustive]
pub struct MixedVisibilityBecomesPlain {
    pub a: i32,
    b: usize,
}

// The positional field is gone even if the struct stops being `#[non_exhaustive]`.
pub struct BecomesExhaustivePlain {
    pub a: i32,
}

mod private {
    #[non_exhaustive]
    pub struct ReexportedBecomesPlain {
        pub a: i32,
    }
}

pub use private::ReexportedBecomesPlain;

// ---- Should not be reported ----

#[non_exhaustive]
pub struct StaysTuple(pub i32);

// Field changes on a struct that stays a tuple struct belong to other lints.
#[non_exhaustive]
pub struct StaysTupleLosesField(pub i32);

// Exhaustive tuple structs are covered by `tuple_struct_to_plain_struct`.
pub struct ExhaustiveBecomesPlain {
    pub a: i32,
}

// No pub fields, so downstream code had no field to access.
#[non_exhaustive]
pub struct PrivateFieldsBecomesPlain {
    a: i32,
    b: usize,
}

#[non_exhaustive]
pub struct EmptyBecomesPlain {}

// The only pub field is `#[doc(hidden)]`, so it is not public API.
#[non_exhaustive]
pub struct DocHiddenFieldBecomesPlain {
    #[doc(hidden)]
    pub a: i32,
}

// The struct itself is not public API.
#[doc(hidden)]
#[non_exhaustive]
pub struct DocHiddenBecomesPlain {
    pub a: i32,
}

#[non_exhaustive]
struct PrivateBecomesPlain {
    pub a: i32,
}

// The whole struct leaving the public API is covered by `struct_now_doc_hidden`.
#[doc(hidden)]
#[non_exhaustive]
pub struct BecomesDocHiddenPlain {
    pub a: i32,
}

// Not a tuple struct to begin with.
#[non_exhaustive]
pub struct PlainBecomesTuple(pub i32);

// Changing to a different type of item is covered by `struct_with_pub_fields_changed_type`.
#[non_exhaustive]
pub enum BecomesEnum {
    A(i32),
}
