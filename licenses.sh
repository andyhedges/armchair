#!/bin/sh
# Write THIRD-PARTY-LICENSES.txt, the notices to include with built copies.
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
line=$(printf '%080d' 0 | tr 0 =)
for font in Hack-Regular emoji-icon-font-mit-license egui-icons; do
    printf '\n%s\nFont: %s\n\n' "$line" "${font%-mit-license}" >> "$out"
    cat "$fonts/$font.txt" >> "$out"
done
echo "Wrote $out"
