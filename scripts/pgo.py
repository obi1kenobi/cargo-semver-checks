"""Train an instrumented cargo-semver-checks binary or merge its raw profiles."""

import argparse
from collections.abc import Iterator
from dataclasses import dataclass
import os
from pathlib import Path
import re
import subprocess
import sys
from typing import assert_never

from generate_pgo_corpus import load_nightlies


@dataclass(frozen=True)
class Workload:
    name: str
    weight: int
    current: Path
    baseline: Path
    options: tuple[str, ...]
    expected_lint: bytes | None = None


def workloads() -> Iterator[Workload]:
    # Model 100 clean checks per breaking check. The six standard library checks
    # each count once, leaving 47 each for the two clean fixtures.
    method = Path("method_generic_disjoint_impls")
    trait = Path("trait_supertrait_where_self_equivalence")
    struct = Path("struct_missing")
    yield Workload(
        "method", 47, method / "new.json", method / "new.json",
        ("-p", method.name, "--release-type", "patch"),
    )
    yield Workload(
        "trait", 47, trait / "new.json", trait / "old.json",
        ("-p", trait.name, "--release-type", "minor"),
    )
    yield Workload(
        "struct", 1, struct / "new.json", struct / "old.json",
        ("-p", struct.name, "--release-type", "patch"), expected_lint=b"struct_missing",
    )
    for crate in ("core", "alloc", "std"):
        doc = Path(crate) / "training.json"
        yield Workload(f"{crate}-ordinary", 1, doc, doc, ("--release-type", "patch"))
        yield Workload(
            f"{crate}-aware", 1, doc, doc,
            ("--release-type", "minor", "-Z", "unstable-options", "--stability-aware"),
        )


def train(binary: Path, corpus: Path, workload: Workload, profile: Path) -> None:
    print(f"Training {profile.name}", flush=True)
    result = subprocess.run(
        [
            binary, "semver-checks",
            "--current-rustdoc", corpus / workload.current,
            "--baseline-rustdoc", corpus / workload.baseline,
            *workload.options, "-v", "--color", "never",
        ],
        # LLVM expands `%` patterns in `LLVM_PROFILE_FILE`. Keep the directory out of it.
        cwd=profile.parent,
        env={**os.environ, "LLVM_PROFILE_FILE": profile.name},
        capture_output=True,
    )
    if workload.expected_lint is None:
        valid = result.returncode == 0
    else:
        failures = re.findall(rb"^--- failure (\S+):", result.stdout, re.MULTILINE)
        valid = result.returncode == 100 and failures == [workload.expected_lint]
    if not valid:
        sys.stderr.buffer.write(result.stdout + result.stderr)
        raise SystemExit(f"Unexpected result for {profile.name} (exit {result.returncode}).")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    training = commands.add_parser("train", help="collect one raw profile per workload")
    training.add_argument("--binary", type=Path, required=True, help="instrumented cargo-semver-checks")
    training.add_argument("--corpus", type=Path, required=True, help="output of generate_pgo_corpus.py")
    training.add_argument("--profiles", type=Path, required=True, help="new directory for raw profiles")
    merge = commands.add_parser("merge", help="merge raw profiles for the optimized build")
    merge.add_argument("--llvm-profdata", required=True, help="llvm-profdata from the build toolchain")
    merge.add_argument(
        "--profiles", type=Path, required=True, help="raw profiles collected at the same revision"
    )
    merge.add_argument("--output", type=Path, required=True, help="merged profile for -Cprofile-use")
    args = parser.parse_args()

    nightlies = load_nightlies()
    if args.command == "train":
        args.profiles.mkdir(parents=True)
        binary = args.binary.resolve()
        corpus = args.corpus.resolve()
    elif args.command == "merge":
        merge_args = [args.llvm_profdata, "merge", "--failure-mode=any", "-o", args.output]
    else:
        assert_never(args.command)

    for version in nightlies:
        for workload in workloads():
            profile = args.profiles / f"{version}-{workload.name}.profraw"
            if args.command == "train":
                train(binary, corpus / version, workload, profile)
            elif args.command == "merge":
                merge_args.append(f"--weighted-input={workload.weight},{profile}")

            # `llvm-profdata` accepts empty files and recursively merges directories.
            if not profile.is_file() or not profile.stat().st_size:
                raise SystemExit(f"Missing or empty raw profile: {profile}")

    if args.command == "merge":
        subprocess.run(merge_args, check=True)


if __name__ == "__main__":
    main()
