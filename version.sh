#!/bin/sh
# The version of both programs, which is kept in Cargo.toml.
#   ./version.sh              print it
#   ./version.sh next minor   print the one after it: patch, minor or major
#   ./version.sh set 1.2.3    change it
set -eu
cd "$(dirname "$0")"

current=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml)

case "${1-}" in
"")
    echo "$current"
    ;;
next)
    IFS=. read -r major minor patch <<EOF
$current
EOF
    case "${2-}" in
    patch) echo "$major.$minor.$((patch + 1))" ;;
    minor) echo "$major.$((minor + 1)).0" ;;
    major) echo "$((major + 1)).0.0" ;;
    *) echo "say patch, minor or major" >&2 && exit 1 ;;
    esac
    ;;
set)
    echo "${2-}" | grep -Eqx '(0|[1-9][0-9]*)(\.(0|[1-9][0-9]*)){2}' ||
        { echo "say a version such as 1.2.3" >&2 && exit 1; }
    sed "s/^version = \".*\"\$/version = \"$2\"/" Cargo.toml > Cargo.toml.new
    mv Cargo.toml.new Cargo.toml
    # Only this project's own entries change.
    cargo update --quiet --workspace
    ;;
*)
    echo "say next, set or nothing" >&2 && exit 1
    ;;
esac
