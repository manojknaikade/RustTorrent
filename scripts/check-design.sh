#!/usr/bin/env bash
# Checks the UI code against docs/visual-design.md: colours, text sizes, fonts and windows
# come from crates/app/src/theme.rs and crate::window, never written out in place.
#
# Fails, listing file:line, when any of these appear in crates/app/src/**/*.rs outside
# theme.rs:
#   Color32::from_rgb  Color32::from_rgba  Color32::from_gray  .size(<number>
#   FontId::new  FontId::proportional  FontId::monospace
#   egui::Window::new  egui::Modal::new
# A line is let through when it, or the line above it, has the comment marker
# `design: allow` (say why next to it), for the rare justified case.
#
# Usage: scripts/check-design.sh   (from any folder)
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

src="crates/app/src"
pattern='Color32::from_rgb|Color32::from_rgba|Color32::from_gray|[.]size[(][[:space:]]*[0-9]|FontId::new|FontId::proportional|FontId::monospace|egui::Window::new|egui::Modal::new'

# Every .rs file but theme.rs, sorted so the report reads the same everywhere.
files=()
while IFS= read -r f; do
    files+=("$f")
done < <(find "$src" -type f -name '*.rs' ! -path "$src/theme.rs" | LC_ALL=C sort)

if [ "${#files[@]}" -eq 0 ]; then
    echo "check-design: no Rust files found under $src" >&2
    exit 2
fi

# awk sees each file in turn; `prev` is the line above (reset at the start of each file).
found="$(awk -v pat="$pattern" '
    FNR == 1 { prev = "" }
    {
        if ($0 ~ pat && index($0, "design: allow") == 0 && index(prev, "design: allow") == 0) {
            line = $0
            sub(/^[[:space:]]+/, "", line)
            printf "%s:%d: %s\n", FILENAME, FNR, line
        }
        prev = $0
    }
' "${files[@]}")"

if [ -n "$found" ]; then
    count="$(printf '%s\n' "$found" | wc -l | tr -d ' ')"
    printf '%s\n' "$found"
    echo
    echo "check-design: $count place(s) set a colour, size, font or window directly." >&2
    echo "Use the tokens and helpers in $src/theme.rs and crate::window (docs/visual-design.md)," >&2
    echo "or mark a justified case with a '// design: allow: <why>' comment on or above the line." >&2
    exit 1
fi

echo "check-design: OK (no hard-coded colours, sizes, fonts or windows outside theme.rs)"
