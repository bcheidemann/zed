---
id: doc-1
title: Working on satellite windows for macOS
created_date: '2026-12-29T15:08:02Z'
labels:
  - macos
---
Read this before picking up any macOS satellite window task.

## Background

Panels can be popped out into "satellite windows" that stay with their editor window (see `FEATURES.md`). This works on Linux.

- `crates/workspace/src/hosting.rs` is the hosting layer. Panels opt in through its `Hostable` trait.
- GPUI comes from [bcheidemann/gpui](https://github.com/bcheidemann/gpui), pinned by revision in the root `Cargo.toml`. GPUI changes go in a PR to that fork's `ben/main`, followed by a revision bump here. "GPUI" paths in the tasks refer to that repository.
- PRs in this repository go into `ben/main`.

## Constraints

- **Do not upgrade to a newer upstream GPUI.** It needs changes in hundreds of files that upstream Zed will make anyway. Keep the GPUI base at the revision upstream Zed uses.
- Keep the diff against upstream small. If a task grows well beyond its estimate, stop and ask.

## Setup

For tasks, run `npm install` once, then `npm run backlog -- task list --plain`. Backlog.md is installed locally, not globally.

You need Xcode with the Metal toolchain, `cmake` and `rustup`. Use `cargo run`, and `./script/clippy` for linting. Testing Finder and Dock opening needs a bundled app from `script/bundle-mac`.

The findings in these tasks come from reading code. Nothing has been built or run on a Mac, and line counts are rough estimates.
