#!/usr/bin/env bash

# check for bash using maximum compatibility sh syntax
if [ -z "$BASH_VERSION" ]; then
    >&2 printf 'This script must be run using the bash shell.\n'
    exit 1
fi

# Script requirements:
# - curl
# - jq

# Fail on first error, on undefined variables, and on failures in pipelines.
set -euo pipefail

# Go to the repo root directory.
cd "$(git rev-parse --show-toplevel)"

# The first argument should be the name of a crate.
CRATE_NAME="$1"

CURRENT_VERSION="$(./scripts/get_current_version.sh "$CRATE_NAME")" || \
    (echo >&2 "No crate named $CRATE_NAME found in workspace."; exit 1)
echo >&2 "Crate $CRATE_NAME current version: $CURRENT_VERSION"

# CI reserves exit code 7 for published versions, but `curl` also returns 7
# when it cannot connect. Map transfer failures to exit code 1.
HTTP_STATUS="$(curl --silent --show-error --output /dev/null --write-out '%{http_code}' \
    -A "cargo-semver-checks is_version_already_uploaded.sh (https://github.com/obi1kenobi/cargo-semver-checks/)" \
    "https://crates.io/api/v1/crates/$CRATE_NAME/$CURRENT_VERSION")" || exit 1

case "$HTTP_STATUS" in
    200)
        echo >&2 "The current version $CURRENT_VERSION is already on crates.io"
        exit 7
        ;;
    404)
        exit 0
        ;;
    *)
        echo >&2 "Unexpected HTTP status $HTTP_STATUS from crates.io"
        exit 1
        ;;
esac
