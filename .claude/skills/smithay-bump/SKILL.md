---
name: smithay-bump
description: How to move the smithay dependency's rev forward in Cargo.toml, including Pila's fork (igalmarino/smithay, branch pila) and its rev-<sha> tags. Use when bumping Smithay, rebasing the fork or dropping a fork fix that landed upstream.
---

# Bumping Smithay

Always make a Smithay bump its own commit:

1. Read Smithay's `CHANGELOG.md` and git log since the previously pinned `rev`.
2. While Pila uses its fork (`Cargo.toml` documents the upstream base `rev` and each carried fix):
   - Tag the previously pinned commit on the fork as `rev-<sha>` so older releases remain
     buildable (where a tag can't be pushed, a branch `claude/smithay-rev-<sha>` keeps it
     instead: don't delete one without its tag).
   - Rebase the `pila` branch onto the new upstream `rev` (or switch back to upstream Smithay once
     all carried fixes land—`Cargo.toml` names what fails without each fix: a test, the build, or
     a bare-metal `scripts/check`).
   - `smithay-drm-extras` comes from the same git source and `rev` as `smithay`: move both
     together, and update `Cargo.lock` and `fuzz/Cargo.lock` (CI builds with `--locked`); then
     `scripts/third-party-licenses`, whose files list the crates built in
     (`packaging::the_license_files_list_the_crates_built_in`).
3. Run the full test suite (`cargo test`), `scripts/check --nested`, and `scripts/apps`, and ask
   the user to verify bare metal (`udev/`).
4. Only once those pass, bare metal included, and at the user's word: move the fork's `pila`
   branch to the rebase (`git push --force-with-lease=pila:<old sha> origin <new sha>:refs/heads/pila`),
   once the old pin is tagged.
