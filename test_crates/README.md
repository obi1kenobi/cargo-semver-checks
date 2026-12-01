# How the testing crate pairs work

In the tests, each lint is ran on _all_ crate pairs from this directory.
Then, the output of a lint (saved in the `../test_outputs` directory)
is a map from the crate pair path to the (sorted) list of query output.

The output of a lint on a crate pair (a pair is a `new` and `old` crate)
is the raw output of a query. The current crate is the `new` one,
and the baseline crate is the `old` one.

Keep the `old` and `new` crates self-contained when possible.
If a test needs a shared path dependency, explain in both manifests why it needs a separate crate.
[`unresolved_trait_defaults`](unresolved_trait_defaults/new/Cargo.toml) defines a trait in a dependency
so rustdoc lists its inherited methods by name and omits their signatures.

By default, `./scripts/regenerate_test_rustdocs.sh` checks timestamps only inside `old` and `new`.
After editing a shared dependency, pass the pair name to regenerate both fixtures.
For example, run `./scripts/regenerate_test_rustdocs.sh unresolved_trait_defaults`.
