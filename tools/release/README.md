# orbita-release

A terminal panel that takes a prepared `release-X.Y.Z` branch through the release, one step at a time.
It is a maintainer tool: it is not part of the `orbita-cli` package, is not shipped, and the frozen surface
does not include it.

```bash
scripts/release.sh X.Y.Z "Title" "README line"      # prepares the files (see tests/release_ready.rs)
# write the blog post and the UPGRADE.md section, commit them on release-X.Y.Z
cargo run --manifest-path tools/release/Cargo.toml  # from the repository root
```

Steps: checks, push the branch, wait for CI on the branch, push to `main`, wait for CI on `main`, tag, GitHub
release, wait for the binaries, verify the assets.

Rules it keeps:

- It runs only on a branch named `release-<version in Cargo.toml>`, and only from the commit it started on.
- A step that pushes, tags or publishes shows its exact commands and waits for `y`. Nothing runs by itself and
  nothing is forced.
- A step cannot start before the previous one is done; the tag step also needs `origin/main` to be this commit.
- A failed wait step offers `r` to rerun only the failed jobs, then waits again.

Outside a `release-X.Y.Z` branch (for example on `main`) it does not publish anything: it opens a read-only view
with the published releases and the workflows that are running or just finished (refreshed every 15 seconds; `r`
refreshes now, `q` quits). It opens with a short animation (any key skips it). The left column lists the published releases, with a first row
that says what is running now; the right panel shows the details of the selected row (the running workflows and the
latest finished ones, or the date and files of a release, fetched when you select it). `↑`/`↓` select. The release panel itself has the same look, with spinners and a progress bar for the jobs of a CI wait, and says whether the version in `Cargo.toml` is already published.

The status view asks GitHub again every 5 minutes; `--interval 30s` (or `5m`, `1h`, at least 5s) changes that, and the
top right corner shows the date and time of the last check.

Keys: `Enter` run the selected step, `y`/`n` answer a question, `↑`/`↓` select, `r` rerun failed jobs, `q` quit.

Needs `git` and an authenticated `gh`. Tests: `cargo test --manifest-path tools/release/Cargo.toml`.
