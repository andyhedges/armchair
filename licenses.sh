#!/bin/sh
# Write THIRD-PARTY-LICENSES.txt, the notices that are built into the app and
# the command. src/licences.rs reads this format.
# Run it after changing dependencies. It needs cargo-about:
#   cargo install --locked cargo-about --features cli
set -eu
cd "$(dirname "$0")"

out=THIRD-PARTY-LICENSES.txt
cargo about generate --locked --workspace -o "$out" about.hbs

# These fonts are inside the epaint_default_fonts library, where cargo-about
# does not look.
fonts=$(cargo metadata --locked --format-version 1 |
    grep -o '"manifest_path":"[^"]*/epaint_default_fonts-[^"]*/Cargo.toml"' |
    head -1 | cut -d'"' -f4 | xargs dirname)/fonts
font() {
    printf '\n%s\n%s\n\nUsed by:\n  %s font, in epaint_default_fonts\n%s\n\n' \
        "$(printf '%080d' 0 | tr 0 =)" "$2" "${1%-mit-license}" \
        "$(printf '%080d' 0 | tr 0 -)"
    cat "$fonts/$1.txt"
}
{
    font Hack-Regular "MIT License and Bitstream Vera License"
    font emoji-icon-font-mit-license "MIT License"
    font egui-icons "MIT License"
} >> "$out"

# Some of the texts have Windows line endings.
tr -d '\r' < "$out" > "$out.new"
mv "$out.new" "$out"
echo "Wrote $out"
