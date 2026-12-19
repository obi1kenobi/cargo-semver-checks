#![no_std]

// Should trigger this lint.
pub union PlainUnion {
    pub a: u32,
    pub b: f32,
    pub c: i64,
}

// Should trigger this lint, private fields don't matter for unions.
pub union UnionWithPrivateField {
    pub a: u32,
    b: f32,
    pub c: i64,
}

// Should trigger this lint once for each new pub field.
pub union TwoFieldsAdded {
    pub a: u32,
    pub b: f32,
    pub c: i64,
}

// Should trigger this lint. Also triggers `repr_c_added`, which is minor too.
#[repr(C)]
pub union BecameReprC {
    pub a: u32,
    pub b: f32,
    pub c: i64,
}

// Should trigger this lint, `repr(align)` alone doesn't fix the layout.
#[repr(align(8))]
pub union ReprAlignOnly {
    pub a: u32,
    pub b: f32,
}

// Should trigger this lint on the reexported path.
mod inner {
    pub union Reexported {
        pub a: u32,
        pub b: f32,
    }
}
pub use inner::Reexported;

// Shouldn't trigger: `union_field_added_with_all_pub_fields` covers repr(C) unions.
#[repr(C)]
pub union ReprCUnion {
    pub a: u32,
    pub b: f32,
    pub c: i64,
}

// Shouldn't trigger: repr(C) combined with other arguments is still repr(C).
#[repr(C, align(8))]
pub union ReprCAligned {
    pub a: u32,
    pub b: f32,
}

// Shouldn't trigger: `repr_c_removed` reports this.
pub union ReprCRemoved {
    pub a: u32,
    pub b: f32,
}

// Shouldn't trigger: the new field is private.
pub union PrivateFieldAdded {
    pub a: u32,
    b: f32,
}

// Shouldn't trigger: the new field is pub(crate).
pub union CrateFieldAdded {
    pub a: u32,
    pub(crate) b: f32,
}

// Shouldn't trigger: the new field is hidden.
pub union HiddenFieldAdded {
    pub a: u32,
    #[doc(hidden)]
    pub b: f32,
}

// Shouldn't trigger: a private field became pub, but no field was added.
pub union PrivateFieldBecamePub {
    pub a: u32,
    pub b: f32,
}

// Shouldn't trigger: the union isn't public API.
#[doc(hidden)]
pub union HiddenUnion {
    pub a: u32,
    pub b: f32,
}

// Shouldn't trigger: the union isn't pub.
pub(crate) union CrateUnion {
    pub a: u32,
    pub b: f32,
}

// Shouldn't trigger: the union isn't reachable.
mod private {
    pub union Unreachable {
        pub a: u32,
        pub b: f32,
    }
}

// Shouldn't trigger: the union is new, `union_added` reports it.
pub union NewUnion {
    pub a: u32,
}
