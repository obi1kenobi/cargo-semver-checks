#![no_std]

// The new pub field should be reported. The new private field, the new pub(crate) field,
// and the new #[doc(hidden)] pub field should not.
pub struct PlainStruct {
    pub existing: i64,
    private: i64,
    pub added: i64,
    added_private: i64,
    pub(crate) added_crate_visible: i64,
    #[doc(hidden)]
    pub added_hidden: i64,
}

// The appended pub field should be reported.
// The existing private field becoming pub should not.
// `struct_no_longer_has_non_pub_fields` also reports the struct, since all
// fields are now public and it can be constructed with a literal.
pub struct TupleStruct(pub i64, pub i64, pub i64);

// A struct whose only field is private. The new pub field should be reported.
pub struct OnlyPrivate {
    private: i64,
    pub added: i64,
}

// A pub(crate) field also prevents downstream struct literals, so the new pub field
// should be reported.
pub struct WithCrateVisibleField {
    pub existing: i64,
    pub(crate) crate_visible: i64,
    pub added: i64,
}

// The only private field becomes pub and a new pub field is added.
// The new field should be reported. `struct_no_longer_has_non_pub_fields` also
// reports the struct, since it is now constructible with a literal.
pub struct PrivateBecomesPubAndAddsField {
    pub existing: i64,
    pub private: i64,
    pub added: i64,
}

// The only private field is removed and a new pub field is added.
// The new field should be reported. `struct_no_longer_has_non_pub_fields` also
// reports the struct, since it is now constructible with a literal.
pub struct LosesPrivateFieldAndAddsPub {
    pub existing: i64,
    pub added: i64,
}

// Exhaustive in the baseline, so the new field should be reported even though
// the struct becomes #[non_exhaustive]. `struct_marked_non_exhaustive` does
// not report this, because that lint only covers structs that previously
// had no private fields.
#[non_exhaustive]
pub struct BecomesNonExhaustive {
    pub existing: i64,
    private: i64,
    pub added: i64,
}

// The tuple struct becomes a plain struct with a new public field.
// Downstream code gains `.added` even though the struct also changes kind.
// `tuple_struct_to_plain_struct` does not report this, because that lint only
// covers tuple structs that previously had no private fields.
// `struct_no_longer_has_non_pub_fields` reports the struct, since it no longer
// has a private field.
pub struct TupleToPlain {
    pub added: i64,
}

// The existing private field becomes pub. No field was added, so nothing should be reported
// by this lint. `struct_no_longer_has_non_pub_fields` reports the struct.
pub struct PrivateBecomesPub {
    pub existing: i64,
}

// Only a new private field is added, so this lint should not report anything.
pub struct AddsOnlyPrivate {
    pub existing: i64,
    private: i64,
    another_private: i64,
}

// No private field in the baseline, so this lint should not report the new field.
// `constructible_struct_adds_field` reports it instead.
pub struct Exhaustive {
    pub existing: i64,
    pub added: i64,
}

// #[non_exhaustive] in the baseline, so this lint should not report the new field.
#[non_exhaustive]
pub struct NonExhaustive {
    pub existing: i64,
    pub added: i64,
}

// #[non_exhaustive] in the baseline, so this lint should not report the new field
// even though the struct also has a private field.
#[non_exhaustive]
pub struct NonExhaustiveWithPrivate {
    pub existing: i64,
    private: i64,
    pub added: i64,
}

// Not public API, so this lint should not report it.
#[doc(hidden)]
pub struct HiddenStruct {
    pub existing: i64,
    private: i64,
    pub added: i64,
}

// No longer public API, so this lint should not report the new field.
// `struct_now_doc_hidden` reports the struct instead.
#[doc(hidden)]
pub struct BecomesHidden {
    pub existing: i64,
    private: i64,
    pub added: i64,
}

// Not public in the baseline, so this lint should not report the new field
// even though the struct becomes public. `exhaustive_struct_with_private_fields_added`
// reports the struct.
pub struct BecomesPublic {
    pub existing: i64,
    private: i64,
    pub added: i64,
}

mod private {
    // Not importable from outside the crate, so this lint should not report it.
    pub struct PrivateModStruct {
        pub existing: i64,
        private: i64,
        pub added: i64,
    }
}

pub struct Reexported {
    pub existing: i64,
    private: i64,
    // Unhiding an existing field should not report a field addition.
    pub previously_hidden: i64,

    // Only Reexported.added should be reported. Each alias is hidden in one version.
    pub added: i64,
}

pub use Reexported as NewlyVisibleAlias;
#[doc(hidden)]
pub use Reexported as NewlyHiddenAlias;
