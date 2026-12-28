"""Prepare rustdoc JSON inputs for profile-guided optimization of cargo-semver-checks."""

import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import tomllib


ROOT = Path(__file__).resolve().parents[1]
NIGHTLIES = Path("scripts/pgo-nightlies.toml")


def load_nightlies() -> dict[str, str]:
    with (ROOT / "Cargo.toml").open("rb") as file:
        dependency = tomllib.load(file)["dependencies"]["trustfall_rustdoc"]
    features = dependency.get("features", [])
    if dependency.get("default-features", True) or "default" in features:
        raise SystemExit(
            "Disable default features for trustfall_rustdoc in Cargo.toml. "
            "Its defaults can enable rustdoc formats that aren't listed in the manifest."
        )
    formats = {feature for feature in features if re.fullmatch(r"v[0-9]+", feature)}

    with (ROOT / NIGHTLIES).open("rb") as file:
        nightlies = tomllib.load(file)
    if nightlies.keys() != formats:
        raise SystemExit(
            f"Update {NIGHTLIES} to match the rustdoc formats "
            f"enabled for trustfall_rustdoc in Cargo.toml.\n"
            f"Expected {sorted(formats)}, found {sorted(nightlies)}."
        )
    return nightlies


def copy_rustdoc(source: Path, destination: Path, version: str) -> None:
    with source.open("rb") as file:
        actual = json.load(file)["format_version"]
    if f"v{actual}" != version:
        raise SystemExit(f"Expected rustdoc format {version} in {source}, found v{actual}.")
    destination.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, destination)


def generate_fixture(nightly: str, host: str, crate: str, side: str, work: Path) -> Path:
    fixture = ROOT / "test_crates" / crate / side
    subprocess.run(
        [
            "cargo", f"+{nightly}", "rustdoc", "--offline", "--lib",
            "--manifest-path", fixture / "Cargo.toml",
            # Match the host's `rust-docs-json` even when Cargo defaults to cross-compilation.
            "--target", host,
            # Cargo resolves these paths relative to `cwd`. `--target-dir` alone leaves
            # the fixture's `Cargo.lock` and any custom `build.build-dir` in use.
            "--target-dir", ".",
            "--config", 'build.build-dir="."',
            "--config", 'resolver.lockfile-path="Cargo.lock"',
            "--", "-Zunstable-options", "--document-private-items", "--document-hidden-items",
            "--output-format=json",
        ],
        cwd=work,
        check=True,
    )
    return work / host / "doc" / f"{crate}.json"


def generate_corpus(output: Path, version: str, nightly: str) -> None:
    subprocess.run(
        [
            "rustup", "toolchain", "install", nightly, "--profile", "minimal",
            "--component", "rust-docs-json", "--no-self-update",
        ],
        check=True,
    )
    sysroot, host = subprocess.check_output(
        ["rustc", f"+{nightly}", "--print", "sysroot", "--print", "host-tuple"],
        text=True,
    ).splitlines()
    docs = Path(sysroot) / "share/doc/rust/json"
    for crate in ("core", "alloc", "std"):
        copy_rustdoc(docs / f"{crate}.json", output / crate / "training.json", version)

    # The method workload compares the new crate with itself.
    fixtures = {
        "method_generic_disjoint_impls": ("new",),
        "trait_supertrait_where_self_equivalence": ("old", "new"),
        "struct_missing": ("old", "new"),
    }
    for crate, sides in fixtures.items():
        for side in sides:
            with tempfile.TemporaryDirectory() as directory:
                source = generate_fixture(nightly, host, crate, side, Path(directory))
                copy_rustdoc(source, output / crate / f"{side}.json", version)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument(
        "--check", action="store_true", help="check format coverage without installing toolchains"
    )
    mode.add_argument("--output", type=Path, help="generate the corpus in a new directory")
    args = parser.parse_args()

    nightlies = load_nightlies()
    if args.check:
        return

    args.output.mkdir(parents=True)
    for version, nightly in nightlies.items():
        generate_corpus(args.output / version, version, nightly)


if __name__ == "__main__":
    main()
