<!-- Thank you for contributing to Becy. -->
## Summary

<!-- What does this pull request change, and why? Link the issue it closes. -->

Closes #

## Type of change

- [ ] Bug fix
- [ ] New feature
- [ ] Editorial or documentation
- [ ] Build, packaging, or CI
- [ ] Refactor with no behaviour change

## How to test

<!-- Give the exact commands or editor steps a reviewer can follow. -->

1.
2.

## Test results

<!-- Paste the commands you ran and their exit status. Do not claim a test you did not run. -->

```text
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Screenshots

<!-- Required for a visible editor change. Use screenshots of the real application. -->

## Checklist

- [ ] The change is focused on one problem.
- [ ] Every scene edit goes through `EditorCommand` and can be undone.
- [ ] `becy_editor` does not depend on game code.
- [ ] New behaviour has a headless test where possible.
- [ ] User-facing documentation and the changelog are updated.
- [ ] No `target/`, `dist/`, `Library/`, secrets, or temporary files are included.
- [ ] I agree to license this contribution under MIT OR Apache-2.0.
