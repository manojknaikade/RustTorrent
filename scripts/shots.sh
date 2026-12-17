#!/usr/bin/env bash
# Takes the test pictures of the app's screens (docs/visual-design.md) in both themes, to
# compare the UI before and after a change. Pictures are not committed.
#
# Usage: scripts/shots.sh <out-dir>   (from any folder)
#
# Builds the app with the `shot` feature (testing only), makes a throwaway data folder and
# sample torrents in <out-dir>/.work, and saves <out-dir>/<theme>-<screen>.png.
#
# Note: each picture starts the real app, so its window briefly appears on screen (about
# 40 of them, one after another; a few minutes in all). Your own RustTorrent data is not
# touched: every run uses the throwaway data folder.
set -euo pipefail

if [ $# -ne 1 ]; then
    echo "usage: $0 <out-dir>" >&2
    exit 2
fi

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
mkdir -p "$1"
out="$(cd "$1" && pwd)"
work="$out/.work"
data="$work/data"
dl="$work/dl"
torrents="$work/torrents"
app="$root/target/debug/rusttorrent"

# Seconds after start before the picture is taken, and the most to wait for it.
after="${RUSTTORRENT_SHOT_AFTER:-5}"
timeout=20

# Every long step (the build, the helpers, the app) runs in the background as $pid and is
# waited for, so a signal stops it at once: bash only runs a trap after a foreground
# command ends, but it breaks out of `wait` straight away.
pid=""
# Stops the running step, if any, and waits for it to exit (the app holds the data
# folder's lock).
stop() {
    if [ -n "$pid" ]; then
        kill "$pid" 2>/dev/null || true
        wait "$pid" 2>/dev/null || true
        pid=""
    fi
}
# Waits for the background step $pid, keeping its exit status.
finish() {
    local status=0
    wait "$pid" || status=$?
    pid=""
    return "$status"
}

# One run per output folder at a time: mkdir either makes the lock or fails, atomically,
# so a second run stops here instead of deleting the first run's .work folder. The lock
# goes when the run ends; after a hard kill, remove it by hand.
lock="$out/.shots.lock"
locked=0
unlock() {
    if [ "$locked" = 1 ]; then
        rmdir "$lock" 2>/dev/null || true
    fi
    locked=0
}
trap 'stop; unlock' EXIT
# INT and TERM are held off while the lock is made, so none can land between mkdir and
# `locked=1` and leave the lock behind. A held-off signal is not delivered later.
trap '' INT TERM
if err="$(mkdir "$lock" 2>&1)"; then
    locked=1
else
    if [ -d "$lock" ]; then
        echo "Another shots.sh run is using $out (remove $lock if none is)." >&2
    else
        echo "Cannot make the lock $lock: $err" >&2
    fi
    exit 1
fi
trap 'stop; unlock; exit 130' INT TERM

echo "Building with the shot feature…"
# From the repository, so only its own cargo settings apply. Every path below is absolute.
cd "$root"
cargo build -p rusttorrent --features shot &
pid=$!
finish

# A fresh throwaway data folder each time. An earlier run leaves a marker in it; a .work
# folder without one is someone else's, so it is left alone.
marker="$work/.rusttorrent-shots"
if [ -e "$work" ]; then
    if [ ! -f "$marker" ]; then
        echo "$work exists and was not made by this script; remove it or choose another folder." >&2
        exit 1
    fi
    rm -rf "$work"
fi
mkdir -p "$data" "$dl" "$torrents"
touch "$marker"

# Sample torrents: a and c have their files in dl (so they finish checking and seed),
# b's files are missing (so it stays downloading, and is the one shown in the add dialog).
python3 -I - "$dl" "$torrents" <<'PY' &
import hashlib, os, sys

def be(x):
    if isinstance(x, int):
        return b"i%de" % x
    if isinstance(x, str):
        x = x.encode()
    if isinstance(x, bytes):
        return b"%d:" % len(x) + x
    if isinstance(x, list):
        return b"l" + b"".join(be(i) for i in x) + b"e"
    if isinstance(x, dict):
        return b"d" + b"".join(be(k) + be(x[k]) for k in sorted(x)) + b"e"
    raise TypeError(type(x))

def mk(root, name, files, out, write=True):
    plen = 16384
    data = b""
    fl = []
    for p, size in files:
        b = os.urandom(size)
        data += b
        fl.append({"length": size, "path": p.split("/")})
        if write:
            fp = os.path.join(root, name, p)
            os.makedirs(os.path.dirname(fp), exist_ok=True)
            with open(fp, "wb") as f:
                f.write(b)
    pieces = b"".join(hashlib.sha1(data[i:i + plen]).digest() for i in range(0, len(data), plen))
    info = {"name": name, "piece length": plen, "pieces": pieces, "files": fl}
    with open(out, "wb") as f:
        f.write(be({"info": info, "comment": "Sample for screenshots"}))

root, out = sys.argv[1], sys.argv[2]
mk(root, "Ubuntu Studio Wallpapers 24.04",
   [("readme.txt", 3000), ("wallpapers/aurora.jpg", 900000), ("wallpapers/dunes.jpg", 700000)],
   os.path.join(out, "a.torrent"))
mk(root, "Open Movie Project — Sintel (4K)",
   [("sintel.mkv", 2500000), ("subs/en.srt", 4000), ("subs/de.srt", 4100)],
   os.path.join(out, "b.torrent"), write=False)
mk(root, "Public domain audiobooks collection",
   [("book1/ch01.mp3", 400000), ("book1/ch02.mp3", 420000), ("cover.png", 50000)],
   os.path.join(out, "c.torrent"))
PY
pid=$!
finish

# Settings: save into dl, add without asking, and one category.
python3 -I - "$data/state.json" "$dl" <<'PY' &
import json, sys
path, dl = sys.argv[1], sys.argv[2]
state = {
    "schema_version": 1,
    "settings": {"download_dir": dl, "ask_before_add": False, "category_dirs": {"Movies": dl}},
}
with open(path, "w") as f:
    json.dump(state, f)
PY
pid=$!
finish


# Seed: one plain run with the three torrents, until the log says all were added.
echo "Adding the sample torrents…"
RUSTTORRENT_DATA_DIR="$data" "$app" "$torrents/a.torrent" "$torrents/b.torrent" "$torrents/c.torrent" \
    >"$work/seed.out" 2>&1 &
pid=$!
log="$data/rusttorrent.log"
added=0
for _ in $(seq 1 120); do
    sleep 0.5
    added="$(grep -c ' Added ' "$log" 2>/dev/null || true)"
    [ "${added:-0}" -ge 3 ] && break
done
# A moment for the session to be saved before the app is stopped.
sleep 2
stop
if [ "${added:-0}" -lt 3 ]; then
    echo "Only ${added:-0} of 3 sample torrents were added (see $log, $work/seed.out)." >&2
    exit 1
fi

taken=0
failed=()

# shot <theme> <name> <env assignments…>: one picture, saved as <theme>-<name>.png.
shot() {
    local theme="$1" name="$2"
    shift 2
    local file
    file="$out/$theme-$(printf '%s' "$name" | tr ' ' '-' | tr '[:upper:]' '[:lower:]').png"
    rm -f "$file" "$file.partial"
    env RUSTTORRENT_DATA_DIR="$data" RUSTTORRENT_SHOT="$file" RUSTTORRENT_SHOT_THEME="$theme" \
        RUSTTORRENT_SHOT_AFTER="$after" "$@" "$app" >>"$work/shots.out" 2>&1 &
    pid=$!
    local waited=0
    while [ ! -s "$file" ] && [ "$waited" -lt $((timeout * 2)) ]; do
        sleep 0.5
        waited=$((waited + 1))
    done
    # The app writes <file>.partial and renames it when complete, so <file> is whole.
    stop
    if [ -s "$file" ]; then
        taken=$((taken + 1))
        echo "  $(basename "$file")"
    else
        failed+=("$(basename "$file")")
        echo "  $(basename "$file"): FAILED (no picture after ${timeout}s)" >&2
    fi
}

pages=("Saving" "Categories" "Adding torrents" "Speed and schedule" "Queue and seeding"
    "Network" "Remote control" "When downloads finish" "Appearance and system" "About")

for theme in dark light; do
    echo "Taking the $theme pictures…"
    for tab in overview files peers trackers; do
        shot "$theme" "$tab" RUSTTORRENT_SHOT_TAB="$tab"
    done
    shot "$theme" add RUSTTORRENT_SHOT_TAB=add RUSTTORRENT_SHOT_ADD="$torrents/b.torrent"
    shot "$theme" create RUSTTORRENT_SHOT_TAB=create \
        RUSTTORRENT_SHOT_SOURCE="$dl/Ubuntu Studio Wallpapers 24.04"
    for dialog in feeds limits quit stats log; do
        shot "$theme" "$dialog" RUSTTORRENT_SHOT_TAB="$dialog"
    done
    for page in "${pages[@]}"; do
        shot "$theme" "settings-$page" RUSTTORRENT_SHOT_TAB=settings RUSTTORRENT_SHOT_PAGE="$page"
    done
done

echo
echo "Took $taken picture(s) in $out."
if [ "${#failed[@]}" -gt 0 ]; then
    echo "${#failed[@]} failed: ${failed[*]} (app output: $work/shots.out)" >&2
    exit 1
fi
