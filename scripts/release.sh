#!/usr/bin/env bash
# Prepare a release: bump the version and write every piece `tests/release_ready.rs` looks for.
#
#   scripts/release.sh X.Y.Z "Short title" "One line for the README table"
#
# It changes files only. It never commits, pushes, tags or publishes: that stays with you
# (see the steps in docs/ or your release guide). Run it on the release branch.
set -euo pipefail

if [ "$#" -ne 3 ]; then
  echo "usage: scripts/release.sh X.Y.Z \"Short title\" \"One line for the README table\"" >&2
  exit 2
fi
NEW="$1"; TITLE="$2"; SUMMARY="$3"
echo "$NEW" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || { echo "'$NEW' is not X.Y.Z" >&2; exit 2; }

cd "$(dirname "$0")/.."
OLD=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
[ "$OLD" != "$NEW" ] || { echo "Cargo.toml is already at $NEW" >&2; exit 1; }
[ ! -e "docs/blog/v$NEW.md" ] || { echo "docs/blog/v$NEW.md already exists" >&2; exit 1; }
if [ -n "$(git status --porcelain)" ]; then
  echo "the working tree is not clean: commit or stash first" >&2; exit 1
fi
DATE=$(date -u +%Y-%m-%d)

OLD="$OLD" NEW="$NEW" TITLE="$TITLE" SUMMARY="$SUMMARY" DATE="$DATE" python3 - <<'PY'
import os, re
old, new, title, summary, date = (os.environ[k] for k in ("OLD", "NEW", "TITLE", "SUMMARY", "DATE"))

def edit(path, fn):
    s = open(path, encoding="utf-8").read()
    out = fn(s)
    assert out != s, f"{path}: nothing changed"
    open(path, "w", encoding="utf-8").write(out)

def once(s, a, b, what):
    assert a in s, f"could not find {what}"
    return s.replace(a, b, 1)

edit("Cargo.toml", lambda s: once(s, f'version = "{old}"', f'version = "{new}"', "the version line"))

def changelog(s):
    s = once(s, "## [Unreleased]\n", f"## [Unreleased]\n\n## [{new}] - {date}\n", "## [Unreleased]")
    s = once(s, f"[Unreleased]: https://github.com/k-wrk/Orbita/compare/v{old}...HEAD",
             f"[Unreleased]: https://github.com/k-wrk/Orbita/compare/v{new}...HEAD\n"
             f"[{new}]: https://github.com/k-wrk/Orbita/compare/v{old}...v{new}", "the [Unreleased] link")
    return s
edit("CHANGELOG.md", changelog)

open(f"docs/blog/v{new}.md", "w", encoding="utf-8").write(f"""# Orbita v{new}: {title}

*Published {date}*

**Orbita v{new}** TODO: one paragraph, in your own words.

## Breaking changes

Read the [UPGRADE guide](https://github.com/k-wrk/Orbita/blob/main/UPGRADE.md) before updating.

- TODO: each breaking or likely change, with its 🔴/🟡 rating (delete this section if there is none).

## What is new

- TODO: the list, from the CHANGELOG.

## Installing

Orbita is not published on crates.io. Install with `cargo install --git`, the installers, or a package manager.

See **[Installation](../getting-started/installation.md)**,
[UPGRADE.md](https://github.com/k-wrk/Orbita/blob/main/UPGRADE.md) and
[CHANGELOG.md](https://github.com/k-wrk/Orbita/blob/main/CHANGELOG.md) for full details.
""")

edit("docs/blog/index.md", lambda s: once(
    s, "## Posts & Releases\n\n",
    f"## Posts & Releases\n\n- **[Orbita v{new}: {title}](v{new}.md)** *({date})*\n  {summary}\n", "## Posts & Releases"))

def nav(s):
    m = re.search(r'^(\s*)\{ "Orbita v', s, re.M)
    assert m, "could not find the blog entries in zensical.toml"
    return s[:m.start()] + f'{m.group(1)}{{ "Orbita v{new} — {title}" = "blog/v{new}.md" }},\n' + s[m.start():]
edit("zensical.toml", nav)

def readme(s):
    s = s.replace(f"releases/tag/v{old}", f"releases/tag/v{new}").replace(f"version-v{old}-", f"version-v{new}-").replace(f'alt="Version v{old}"', f'alt="Version v{new}"')
    return once(s, "| **1.0.0** |", f"| **{new}** | {summary} |\n| **1.0.0** |", "the README table")
edit("README.md", readme)
edit("docs/index.md", lambda s: once(s, f"v{old} • ", f"v{new} • ", "the docs badge"))
print(f"{old} -> {new}: files written")
PY

cargo build >/dev/null
# The surface hash in UPGRADE.md follows the surface snapshot.
WANT=$(cargo test --test upgrade_contract 2>&1 | grep -o 'surface-hash: [0-9a-f]*' | head -1 | cut -d' ' -f2 || true)
if [ -n "${WANT:-}" ]; then
  python3 - "$WANT" <<'PY'
import re, sys
p = "UPGRADE.md"
s = open(p, encoding="utf-8").read()
s = re.sub(r"<!-- surface-hash: [0-9a-f]+ -->", f"<!-- surface-hash: {sys.argv[1]} -->", s, count=1)
open(p, "w", encoding="utf-8").write(s)
PY
  echo "UPGRADE.md surface hash: $WANT"
fi

cat <<EOF

Now:
  1. Write the TODO parts of docs/blog/v$NEW.md (tests/release_ready.rs fails until they are gone).
  2. Write the UPGRADE.md section for $NEW (🔴/🟡/🟢) and check CHANGELOG.md.
  3. cargo fmt && cargo clippy --lib --bins --tests -- -D warnings && cargo test --lib --bins --tests --no-fail-fast
  4. git add -A && git commit; push the BRANCH (CI runs on release-*), then main when it is green.
EOF
