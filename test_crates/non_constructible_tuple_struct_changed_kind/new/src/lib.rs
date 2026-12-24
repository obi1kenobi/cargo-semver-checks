#![no_std]

// ---- Should be reported ----

#[non_exhaustive]
pub struct BecomesPlain {
    pub a: i32,
    pub b: usize,
}

#[non_exhaustive]
pub struct BecomesUnit;

// One pub field is enough, and it doesn't have to be the first field.
#[non_exhaustive]
pub struct MixedVisibilityBecomesPlain {
    a: i32,
    pub b: usize,
}

// The positional field is gone even if the struct stops being `#[non_exhaustive]`.
pub struct BecomesExhaustivePlain {
    pub a: i32,
}

// Exhaustive, but the private field prevents construction outside this crate.
pub struct PrivateFieldBecomesPlain {
    pub a: i32,
    b: usize,
}

pub struct PrivateFieldBecomesUnit;

// A `pub(crate)` field prevents construction outside this crate too.
pub struct RestrictedFieldBecomesPlain {
    pub a: i32,
    pub(crate) b: usize,
}

// The positional field is gone even if the struct also becomes `#[non_exhaustive]`.
#[non_exhaustive]
pub struct PrivateFieldBecomesNonExhaustivePlain {
    pub a: i32,
    b: usize,
}

mod private {
    // Only `ReexportedBecomesPlain` should be reported. Each alias is hidden in one version.
    #[non_exhaustive]
    pub struct ReexportedBecomesPlain {
        pub a: i32,
    }

    // Not importable, so it should not be reported.
    #[non_exhaustive]
    pub struct UnexportedBecomesPlain {
        pub a: i32,
    }
}

pub use private::ReexportedBecomesPlain;
pub use private::ReexportedBecomesPlain as NewlyVisibleAlias;
#[doc(hidden)]
pub use private::ReexportedBecomesPlain as NewlyHiddenAlias;

// ---- Should not be reported ----

// A field removed from a struct that stays a tuple struct is covered
// by `struct_pub_field_missing`.
#[non_exhaustive]
pub struct StaysTupleLosesField(pub i32);

// Exhaustive constructible tuple structs changing to plain structs are covered
// by `tuple_struct_to_plain_struct`.
pub struct ExhaustiveBecomesPlain {
    pub a: i32,
}

// All fields are pub, so the struct was constructible despite the `#[doc(hidden)]` field.
// This is also covered by `tuple_struct_to_plain_struct`.
pub struct ExhaustiveDocHiddenFieldBecomesPlain {
    pub a: i32,
    #[doc(hidden)]
    pub b: usize,
}

// No pub fields, so downstream code had no field to access.
#[non_exhaustive]
pub struct PrivateFieldsBecomesPlain {
    a: i32,
    pub(crate) b: usize,
}

pub struct ExhaustivePrivateFieldsBecomesPlain {
    a: i32,
    pub(crate) b: usize,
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

// The struct was not public API in the old version.
#[non_exhaustive]
pub struct DocHiddenBecomesVisiblePlain {
    pub a: i32,
}

// The whole struct leaving the public API is covered by `struct_now_doc_hidden`.
#[doc(hidden)]
#[non_exhaustive]
pub struct BecomesDocHiddenPlain {
    pub a: i32,
}

#[non_exhaustive]
struct PrivateBecomesPlain {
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
