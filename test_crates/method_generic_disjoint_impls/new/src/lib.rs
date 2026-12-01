#![no_std]

// Calls such as `Partial::<u8>::reorder::<u16, 0>()` break when the
// generic arguments exchange positions. Calls supplying the old number of type
// or const arguments also break, but the u16 methods retain those call forms.
// TODO: Report the u8 changes once impl targets can be matched. Until then,
// these remain false negatives; new-new comparisons must reject invented changes.
pub struct Partial<T>(pub T);
impl Partial<u8> {
    pub fn reorder<const N: usize, T>() {}
    pub fn type_count<T, U>() {}
    pub fn const_count<const N: usize, const M: usize>() {}
}
impl Partial<u16> {
    pub fn reorder<T, const N: usize>() {}
    pub fn type_count<T>() {}
    pub fn const_count<const N: usize>() {}
}

// Each impl adopts the other's generic argument order and counts. Explicit
// calls to both impls break although the available orders and counts are unchanged.
// TODO: Report these changes once impl targets can be matched. Both old-old
// and new-new comparisons must remain free of false positives.
pub struct Swapped<T>(pub T);
impl Swapped<u8> {
    pub fn reorder<const N: usize, T>() {}
    pub fn type_count<T, U>() {}
    pub fn const_count<const N: usize, const M: usize>() {}
}
impl Swapped<u16> {
    pub fn reorder<T, const N: usize>() {}
    pub fn type_count<T>() {}
    pub fn const_count<const N: usize>() {}
}

// Only the u8 methods change. Calls such as `Converged::<u8>::type_count::<i32>()`
// and `Converged::<u8>::const_count::<1>()` now need a second generic argument.
// TODO: Report both count changes and both reordered positions on u8 once we can match impl targets.
pub struct Converged<T>(pub T);
impl Converged<u8> {
    pub fn reorder<const N: usize, T>() {}
    pub fn type_count<T, U>() {}
    pub fn const_count<const N: usize, const M: usize>() {}
}
impl Converged<u16> {
    pub fn reorder<const N: usize, T>() {}
    pub fn type_count<T, U>() {}
    pub fn const_count<const N: usize, const M: usize>() {}
}

// Both the u8 and u16 methods exchange their type and const arguments.
// TODO: Report both reordered positions on each impl once impl targets can be matched.
pub struct BothChanged<T>(pub T);
impl BothChanged<u8> {
    pub fn reorder<const N: usize, T>() {}
}
impl BothChanged<u16> {
    pub fn reorder<const N: usize, T>() {}
}

// The first two arguments of `DistinctOrders::<u8>::reorder::<i32, 1, 2, i64>()`
// exchange positions. The u16 method still accepts a const at position 2,
// but explicit calls on u8 now require a type there.
// TODO: Report both reordered positions on u8 once impl targets can be matched.
pub struct DistinctOrders<T>(pub T);
impl DistinctOrders<u8> {
    pub fn reorder<const N: usize, T, const M: usize, U>() {}
}
impl DistinctOrders<u16> {
    pub fn reorder<const N: usize, const M: usize, T, U>() {}
}

// Adding methods on Added<u16> preserves all existing calls on Added<u8>.
// The new methods' different generic argument order and counts are not changes
// to the old declarations.
pub struct Added<T>(pub T);
impl Added<u8> {
    pub fn reorder<T, const N: usize>() {}
    pub fn type_count<T>() {}
    pub fn const_count<const N: usize>() {}
}
impl Added<u16> {
    pub fn reorder<const N: usize, T>() {}
    pub fn type_count<T, U>() {}
    pub fn const_count<const N: usize, const M: usize>() {}
}

// Both functions exchange the first type and const arguments, but each also
// changes one parameter count. Report these through the corresponding count
// lint; neither reordering lint should duplicate those reports.
pub struct CountChanged;
impl CountChanged {
    pub fn type_count<const N: usize, T, U>() {}
    pub fn const_count<const N: usize, T, const M: usize>() {}
}

// The u8 method leaves the supported API without changing generic parameters.
// Do not mistake the unchanged u16 method for its replacement.
// TODO: Attribute the API loss to u8 once impl targets can be matched.
pub struct HiddenOriginal<T>(pub T);
impl HiddenOriginal<u8> {
    #[doc(hidden)]
    pub fn reorder<T, const N: usize>() {}
}
impl HiddenOriginal<u16> {
    pub fn reorder<const N: usize, T>() {}
}

// The u8 method becomes private, while its generic parameters and the public
// u16 method stay unchanged. This is an API removal, not a parameter reorder.
// TODO: Attribute the API loss to u8 once impl targets can be matched.
pub struct PrivateOriginal<T>(pub T);
impl PrivateOriginal<u8> {
    fn reorder<T, const N: usize>() {}
}
impl PrivateOriginal<u16> {
    pub fn reorder<const N: usize, T>() {}
}

// The public u8 method exchanges type and const arguments while a hidden
// same-named u16 method retains the old order. Without impl matching,
// the hidden declaration could instead be the old method leaving the public API.
// TODO: Report the u8 reorder once impl targets can be matched.
pub struct HiddenSibling<T>(pub T);
impl HiddenSibling<u8> {
    pub fn reorder<const N: usize, T>() {}
}
impl HiddenSibling<u16> {
    #[doc(hidden)]
    pub fn reorder<T, const N: usize>() {}
}

// These traits exist in both versions, so the following changes do not
// require downstream users to add new imports.
pub trait OriginalOrder {
    fn reorder<T, const N: usize>();
}

pub trait Reordered {
    fn reorder<const N: usize, T>();

    // A different function's parameter order cannot preserve calls to `reorder`.
    fn unrelated<T, const N: usize>() {}
}

// Calls on TraitPreserved<u8> move to its existing trait implementation.
// An unrelated inherent method on u16 remains. Its different generic argument
// order must not be reported as a change to the u8 method.
pub struct TraitPreserved<T>(pub T);
impl TraitPreserved<u16> {
    pub fn reorder<const N: usize, T>() {}
}
impl OriginalOrder for TraitPreserved<u8> {
    fn reorder<T, const N: usize>() {}
}

// The inherent function changes from <T, N> to <N, T>. It shadows the trait
// function in both versions, so report each reordered position at most once.
// The old-old comparison must not diagnose the trait's already-different order.
pub struct ForwardShadowed;
impl ForwardShadowed {
    pub fn reorder<const N: usize, T>() {}
}
impl Reordered for ForwardShadowed {
    fn reorder<const N: usize, T>() {}
}

// The unchanged trait function has the old parameter order, but cannot preserve
// calls to ReverseShadowed::reorder because the changed inherent function shadows it.
// Report both reordered positions in the inherent function.
pub struct ReverseShadowed;
impl ReverseShadowed {
    pub fn reorder<const N: usize, T>() {}
}
impl OriginalOrder for ReverseShadowed {
    fn reorder<T, const N: usize>() {}
}

// With Reordered in scope, Fallback::reorder now resolves to the trait function.
// Its changed generic argument order breaks the old explicit call and must be reported.
pub struct Fallback;
impl Reordered for Fallback {
    fn reorder<const N: usize, T>() {}
}

// A public doc-hidden inherent function still shadows the trait function.
// Its parameter order is unchanged, so report only its removal from the supported API.
pub struct HiddenShadow;
impl HiddenShadow {
    #[doc(hidden)]
    pub fn reorder<T, const N: usize>() {}
}
impl Reordered for HiddenShadow {
    fn reorder<const N: usize, T>() {}
}

// A private inherent function does not block the public trait function in an
// external call to PrivateShadow::reorder. With Reordered in scope, the new call
// uses the trait's different parameter order, so report both reordered positions.
pub struct PrivateShadow;
impl PrivateShadow {
    fn reorder<T, const N: usize>() {}
}
impl Reordered for PrivateShadow {
    fn reorder<const N: usize, T>() {}
}

// Only the u8 methods change their generic parameter counts; the u16 methods
// retain their existing counts and order. Explicit u8 calls break through count
// changes, so the unchanged u16 declarations must not be diagnosed as reordered.
// TODO: Report the u8 count changes once impl targets can be matched.
pub struct MixedCounts<T>(pub T);
impl MixedCounts<u8> {
    pub fn type_removed<const N: usize>() {}
    pub fn const_removed<T>() {}

    // An unrelated function's counts do not preserve the other functions' calls.
    pub fn unrelated<T, const N: usize>() {}
}
impl MixedCounts<u16> {
    pub fn type_removed<const N: usize, T>() {}
    pub fn const_removed<T, const N: usize>() {}
}

// Calls passing () remain valid for the value argument, but their explicit
// type and const arguments exchange positions. Report both reordered positions
// whether an `impl Trait` parameter is removed or added: its compiler-generated
// type parameter does not change the number of explicitly supplied arguments.
pub struct SyntheticReordered;
impl SyntheticReordered {
    pub fn remove_impl_trait<const N: usize, T>(_: ()) {}
    pub fn add_impl_trait<const N: usize, T>(_: impl Send) {}
}

// The number of explicit type arguments changes, while adding or removing
// `impl Trait` keeps the total number of type parameters unchanged.
// Report the explicit count change only, without duplicate reorder reports.
pub struct SyntheticCountChanged;
impl SyntheticCountChanged {
    pub fn remove_impl_trait<const N: usize, T, U>(_: ()) {}
    pub fn add_impl_trait<const N: usize, T>(_: impl Send) {}
}

// This unrelated method accepts no generic arguments. It cannot preserve
// the old argument order of `Converged::<u8>::reorder`.
impl Converged<u32> {
    pub fn unrelated() {}
}

// A doc-hidden trait function still preserves explicit calls
// on HiddenTraitPreserved<u8> after its inherent method is removed.
// Do not mistake the unchanged u16 method for a reordered replacement.
pub struct HiddenTraitPreserved<T>(pub T);
impl HiddenTraitPreserved<u16> {
    pub fn reorder<const N: usize, T>() {}
}
impl OriginalOrder for HiddenTraitPreserved<u8> {
    #[doc(hidden)]
    fn reorder<T, const N: usize>() {}
}

// Explicit type and const arguments exchange positions on u8 even for calls
// passing () in both versions. The new `impl Send` parameter adds no explicit
// type argument, and the trait function takes no value argument.
// TODO: Report both reordered positions on u8 once impl targets can be matched.
pub struct GenericSyntheticReordered<T>(pub T);
impl GenericSyntheticReordered<u8> {
    pub fn reorder<const N: usize, T>(_: impl Send) {}
}
impl Reordered for GenericSyntheticReordered<u8> {
    fn reorder<const N: usize, T>() {}
}

// These u8 methods gain a const or type argument, while the u16 methods
// keep the old counts. Their different order does not establish that the
// u8 methods were reordered. TODO: Report the count changes once impl targets
// can be matched, retaining the existing conservative count-lint behavior.
impl MixedCounts<u8> {
    pub fn const_added<const N: usize, T, const M: usize>() {}
    pub fn type_added<T, U, const N: usize>() {}
}
impl MixedCounts<u16> {
    pub fn const_added<const N: usize, T>() {}
    pub fn type_added<T, const N: usize>() {}
}

// An unrelated inherent function cannot prevent calls to Fallback::reorder
// from resolving to the trait function after its inherent declaration is removed.
impl Fallback {
    pub fn unrelated() {}
}

// Both traits are implemented in both versions. Importing only OriginalOrder
// preserves explicit calls after the inherent function disappears.
// The other trait's different parameter order must not be reported as a change.
pub struct NongenericTraitPreserved;
impl OriginalOrder for NongenericTraitPreserved {
    fn reorder<T, const N: usize>() {}
}
impl Reordered for NongenericTraitPreserved {
    fn reorder<const N: usize, T>() {}
}

// The doc-hidden implementation of OriginalOrder::reorder preserves explicit calls
// when the inherent function disappears and only OriginalOrder is imported.
// The public Reordered implementation must not cause a reorder report merely
// because the function preserving the old call is hidden from documentation.
pub struct NongenericHiddenTraitPreserved;
impl OriginalOrder for NongenericHiddenTraitPreserved {
    #[doc(hidden)]
    fn reorder<T, const N: usize>() {}
}
impl Reordered for NongenericHiddenTraitPreserved {
    fn reorder<const N: usize, T>() {}
}

// The u8 method becomes doc-hidden and exchanges its type and const arguments.
// The unchanged u16 method must not be mistaken for its public replacement.
// TODO: Report the u8 API loss once impl targets can be matched; until then,
// neither the hiding lint nor the reordering lints should report this change.
pub struct GenericHiddenReordered<T>(pub T);
impl GenericHiddenReordered<u8> {
    #[doc(hidden)]
    pub fn reorder<const N: usize, T>() {}
}
impl GenericHiddenReordered<u16> {
    pub fn reorder<const N: usize, T>() {}
}

// The inherent function's new parameter order breaks explicit calls, but it
// also becomes doc-hidden. Report only that API loss. Its public inherent
// declaration still shadows the trait function despite being hidden.
pub struct HiddenChangedShadow;
impl HiddenChangedShadow {
    #[doc(hidden)]
    pub fn reorder<const N: usize, T>() {}
}
impl Reordered for HiddenChangedShadow {
    fn reorder<const N: usize, T>() {}
}

// The u8 method disappears. The surviving u16 method already used the opposite order.
pub struct RemovedOriginal<T>(pub T);
impl RemovedOriginal<u16> {
    pub fn reorder<const N: usize, T>() {}
}

// Each version has a single method named `reorder`, on a different instantiation.
pub struct ReplacedImpl<T>(pub T);
impl ReplacedImpl<u16> {
    pub fn reorder<const N: usize, T>() {}
}

// The old method requires a nondefault type argument. Removing that parameter
// makes the old receiver type impossible to name, regardless of method argument order.
pub struct LosesParameter(core::marker::PhantomData<u8>);
impl LosesParameter {
    pub fn reorder<const N: usize, T>(&self) {}
}

// A caller with `x: &GainsParameter` loses `x.reorder::<u8, 1>()` with either argument order.
// The lints report a reorder because the method on the new `GainsParameter<1>` swaps the arguments.
pub struct GainsParameter<const N: usize = 0>;
impl GainsParameter<1> {
    pub fn reorder<const N: usize, T>(&self) {}
}

// Two traits supply the reordered function after the inherent declaration disappears.
// Report each reordered position once and identify both current declarations.
pub struct TwoTraitReplacements;

pub trait AlsoReordered {
    fn reorder<const M: usize, U>();
}
impl AlsoReordered for TwoTraitReplacements {
    fn reorder<const M: usize, U>() {}
}
impl Reordered for TwoTraitReplacements {
    fn reorder<const N: usize, T>() {}
}

// Removing `read` on u8 breaks `RemovedOriginal::<u8>::read::<i32, 1>()`.
// The surviving u16 method already took four generic arguments.
impl RemovedOriginal<u16> {
    pub fn read<T, const N: usize, U, const M: usize>() {}
}

// The u8 method leaves the documented API. `HiddenOriginal::<u8>::read::<i32, 1>()`
// still compiles, and the u16 method keeps its four generic arguments.
impl HiddenOriginal<u8> {
    #[doc(hidden)]
    pub fn read<T, const N: usize>() {}
}
impl HiddenOriginal<u16> {
    pub fn read<T, const N: usize, U, const M: usize>() {}
}

// Making the u8 method private breaks `PrivateOriginal::<u8>::read::<i32, 1>()`.
// The public method on u16 keeps its four generic arguments.
impl PrivateOriginal<u8> {
    fn read<T, const N: usize>() {}
}
impl PrivateOriginal<u16> {
    pub fn read<T, const N: usize, U, const M: usize>() {}
}

// Each version has a single `read`. Moving it to u16 makes `ReplacedImpl::<u8>::read`
// unavailable regardless of how many generic arguments the caller supplies.
impl ReplacedImpl<u16> {
    pub fn read<T, const N: usize, U, const M: usize>() {}
}

// A caller with `x: &LosesParameter<u16>` can no longer name the receiver
// of `x.read::<i32, 1>()` after the type parameter is removed.
impl LosesParameter {
    pub fn read<T, const N: usize, U, const M: usize>(&self) {}
}

// A caller with `x: &GainsParameter` loses `x.read::<i32, 1>()` because
// the new method requires a receiver with the nondefault const argument 1.
impl GainsParameter<1> {
    pub fn read<T, const N: usize, U, const M: usize>(&self) {}
}

pub struct Pair<A, B = u16>(A, B);

pub fn make_pair() -> Pair<u8, u16> {
    Pair(0, 0)
}

// A caller can obtain a `Pair` from `make_pair()` without naming its type arguments.
// Calling `reorder::<u8, 1>()` on that value breaks, while `unchanged::<u8, 1>()` still works.
impl<A, B> Pair<A, B> {
    pub fn reorder<const N: usize, T>(&self) {}
    pub fn unchanged<T, const N: usize>(&self) {}
    pub fn encode<const N: usize, T>(&self) {}
}

// On a value from `make_pair()`, both `encode::<u8, 1>()` and `decode::<u8, 1>()`
// need their arguments swapped. The lints report `decode` even though its current impl
// requires `LowerHex` on the first type argument. The same bound on the baseline `encode` impl
// keeps it out of the comparison because other legal arguments, such as `bool`, do not satisfy it.
// TODO: Report the `encode` reorder once we can match restricted impls across releases.
impl<A: core::fmt::LowerHex, B> Pair<A, B> {
    pub fn decode<const N: usize, T>(&self) {}
}

pub trait Decode<Input> {
    fn decode<const N: usize, T>();
}

// `type G = GainsParameter;` now selects `GainsParameter<0>`. With `Decode` in scope,
// callers can replace `G::decode::<u8, 1>()` with `G::decode::<1, u8>()`.
// Rustdoc also lists this impl on `LosesParameter`, which loses `decode` with either argument order.
// TODO: Stop reporting a reorder on `LosesParameter` once the query can tell where
// the function is callable. Keep reporting the reorder on `GainsParameter`.
impl<const M: usize> Decode<LosesParameter> for GainsParameter<M> {
    fn decode<const N: usize, T>() {}
}

// The reorder report cites both impls, although this one supplies `decode` only on
// the new `GainsParameter<1>`. Only the impl above supplies `GainsParameter::<0>::decode`.
impl Decode<()> for GainsParameter<1> {
    fn decode<const N: usize, T>() {}
}

#[derive(Clone, Copy)]
pub struct BlanketFallback;

pub trait BlanketReordered {
    fn blanket_reorder<const N: usize, T>() {}
}

// `BlanketFallback` implements `Copy`, so with `BlanketReordered` in scope,
// callers can replace `BlanketFallback::blanket_reorder::<u8, 1>()`
// with `BlanketFallback::blanket_reorder::<1, u8>()`.
impl<X: Copy> BlanketReordered for X {}

pub trait Inspect {
    fn inspect<const N: usize, T>(&self) {}
}

// With `Inspect` in scope, `x.inspect::<u8, 1>()` must become `x.inspect::<1, u8>()`
// for both `x: &LosesParameter` and `x: &GainsParameter`.
// Report both reorders even though the method now comes from a blanket impl.
impl<T> Inspect for T {}
