# Contributing to Orbita

## Workflow

1. Open an issue (or comment on one) before large changes.
2. Branch from `main`; keep each pull request about **one topic**.
3. Run before pushing: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and `cargo audit`.
4. Keep files under 1000 lines (enforced by `tests/layout.rs`) and read [ARCHITECTURE.md](ARCHITECTURE.md) to see where new code belongs.

## Commits

Use Conventional Commits (`feat(db): …`, `fix(router): …`, `docs: …`, `security: …`).
**Small, themed commits**: do not mix documentation with code, and do not bundle several
unrelated fixes in one commit — a security change must be reviewable on its own. A commit
with a title like `security` and 20+ files is a red flag.

## Security changes

- Every fix needs a regression test that fails without it.
- Documented options must be implemented: `src/doc_contract.rs` fails the build otherwise.
  Unknown options must raise an error, never fall back to a permissive default.
- Record the change in `CHANGELOG.md` (*Security*) and, if it breaks compatibility,
  in `UPGRADE.md`.
- Report vulnerabilities privately, see [SECURITY.md](SECURITY.md).
