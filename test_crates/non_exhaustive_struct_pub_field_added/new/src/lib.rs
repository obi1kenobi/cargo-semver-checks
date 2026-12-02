#![no_std]

// The new pub field should be reported. The new private field, the new pub(crate) field,
// and the new #[doc(hidden)] pub field should not.
#[non_exhaustive]
pub struct PlainStruct {
    pub existing: i64,
    pub added: i64,
    added_private: i64,
    pub(crate) added_crate_visible: i64,
    #[doc(hidden)]
    pub added_hidden: i64,
}

// The appended pub field should be reported. The existing private field becoming pub,
// the new #[doc(hidden)] pub field, and the new private field should not.
#[non_exhaustive]
pub struct TupleStruct(pub i64, pub i64, pub i64, #[doc(hidden)] pub i64, i64);

// Downstream crates can only match a #[non_exhaustive] unit struct as `UnitStruct { .. }`,
// so becoming a plain struct with a pub field is a field addition. It should be reported.
#[non_exhaustive]
pub struct UnitStruct {
    pub added: i64,
}

// A unit struct that becomes a tuple struct. The new field should be reported.
#[non_exhaustive]
pub struct UnitToTuple(pub i64);

// The first field of a tuple struct with no fields should be reported.
#[non_exhaustive]
pub struct EmptyTupleStruct(pub i64);

// Downstream crates can't use the constructor or tuple patterns of a #[non_exhaustive]
// tuple struct, so this is like renaming field `0`. The new named field should be reported.
#[non_exhaustive]
pub struct TupleToPlain {
    pub named: i64,
}

// The reverse of the above. The new field `0` should be reported.
#[non_exhaustive]
pub struct PlainToTuple(pub i64);

// The first field of a struct with no fields should be reported.
#[non_exhaustive]
pub struct EmptyStruct {
    pub added: i64,
}

// #[non_exhaustive] in the baseline, so the new field should be reported even though
// the attribute is removed. `struct_no_longer_non_exhaustive` also reports the struct.
pub struct LosesNonExhaustive {
    pub existing: i64,
    pub added: i64,
}

// #[non_exhaustive] with a private field as well. The new pub field should be reported.
#[non_exhaustive]
pub struct WithPrivateField {
    pub existing: i64,
    private: i64,
    pub added: i64,
}

// The existing private and pub(crate) fields become pub.
// No field was added, so nothing should be reported.
#[non_exhaustive]
pub struct PrivateBecomesPub {
    pub existing: i64,
    pub crate_visible: i64,
}

// Not #[non_exhaustive], so this lint should not report the new field.
// `constructible_struct_adds_field` reports it instead.
pub struct Exhaustive {
    pub existing: i64,
    pub added: i64,
}

// Not #[non_exhaustive], so this lint should not report the new field.
pub struct ExhaustiveWithPrivateField {
    pub existing: i64,
    private: i64,
    pub added: i64,
}

// Not #[non_exhaustive] in the baseline, so this lint should not report the new field
// even though the attribute is added. `struct_marked_non_exhaustive` reports the struct.
#[non_exhaustive]
pub struct BecomesNonExhaustive {
    pub existing: i64,
    pub added: i64,
}

// Not public API, so this lint should not report it.
#[doc(hidden)]
#[non_exhaustive]
pub struct HiddenStruct {
    pub existing: i64,
    pub added: i64,
}

// No longer public API, so this lint should not report the new field.
// `struct_now_doc_hidden` reports the struct instead.
#[doc(hidden)]
#[non_exhaustive]
pub struct BecomesHidden {
    pub existing: i64,
    pub added: i64,
}

// Not public in the baseline, so this lint should not report the new field
// even though the struct becomes public. `non_exhaustive_struct_added` reports the struct.
#[non_exhaustive]
pub struct BecomesPublic {
    pub existing: i64,
    pub added: i64,
}

mod private {
    // Not importable from outside the crate, so this lint should not report it.
    #[non_exhaustive]
    pub struct PrivateModStruct {
        pub existing: i64,
        pub added: i64,
    }

    // Importable through the `pub use` below, so the new field should be reported.
    #[non_exhaustive]
    pub struct ReexportedFromPrivateMod {
        pub existing: i64,
        pub added: i64,
    }
}

pub use private::ReexportedFromPrivateMod;

#[non_exhaustive]
pub struct Reexported {
    // Unhiding an existing field should not report a field addition.
    pub previously_hidden: i64,

    // Only Reexported.added should be reported. Each alias is hidden in one version.
    pub added: i64,
}

pub use Reexported as NewlyVisibleAlias;
#[doc(hidden)]
pub use Reexported as NewlyHiddenAlias;
