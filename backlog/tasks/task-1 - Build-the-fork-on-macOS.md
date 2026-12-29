---
id: TASK-1
title: Build the fork on macOS
status: Done
assignee: []
created_date: '2026-12-29T15:08:02Z'
updated_date: '2026-12-29T17:17:54Z'
field_updated_at:
  status: '2026-12-29T17:17:54.257Z'
  content: '2026-12-29T17:17:54.257Z'
labels:
  - macos
milestone: m-0
dependencies: []
documentation:
  - doc-1
priority: high
type: task
ordinal: 1000
workflow_history:
  - at: '2026-12-29T15:08:02Z'
    status: To Do
  - at: '2026-12-29T16:08:11Z'
    from: To Do
    status: In Progress
  - at: '2026-12-29T17:17:54Z'
    from: In Progress
    status: Done
    checked: {ac: [1, 2, 3]}
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
The GPUI additions have never been compiled for macOS.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Zed builds and starts on a Mac
- [x] #2 cargo test -p workspace -p agent_ui passes
- [x] #3 Any compile errors are fixed
<!-- AC:END -->

## Comments

<!-- COMMENTS:BEGIN -->
created: 2026-12-29T16:08:10Z

---

The macOS GPUI backend type-checks for aarch64-apple-darwin from Linux, before and after the TASK-3 changes, so no compile fixes were needed there. Zed itself has not been compiled for macOS, and nothing has been linked or run on macOS.

---

created: 2026-12-29T17:17:54Z

---

Built and run on macOS 15.6.1 (Apple silicon) with Xcode 26.3, the Metal toolchain, cmake and Rust 1.100.0. No compile fixes were needed. Tests on macOS against the local GPUI branch: agent_ui 619, workspace 339 and outline_panel 47 pass, and ./script/clippy is clean. One satellite test failed at first on macOS and led to the fix described in TASK-3.

---
<!-- COMMENTS:END -->
