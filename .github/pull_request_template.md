## What changed and why

<!-- What does this change, and what problem does it solve? Link the issue: "Fixes #123". -->

## Checklist

- [ ] CI is green, including `e2e (linux, fast)`. A red check is fixed in this PR, not merged around.
- [ ] `cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass
- [ ] Tests cover the change (unit test, or a case in `tests/e2e/` for anything the user sees: output, exit code, flags)
- [ ] User-facing change: `--help`, `docs/reference.md` and `CHANGELOG.md` ("Unreleased") are updated
- [ ] User-facing change: docs PR in keenable-external-docs: <!-- link, or "not user-facing" -->
- [ ] API surface change: keenable-sdk PR or issue: <!-- link, or "none" -->
- [ ] No command, flag or output field is removed or renamed (or the description says so)
