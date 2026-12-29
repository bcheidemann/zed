---
id: TASK-3
title: Keep satellites with their editor window on macOS
status: To Do
assignee: []
created_date: '2026-12-29T15:08:02Z'
labels:
  - macos
milestone: m-0
dependencies:
  - TASK-2
documentation:
  - doc-1
priority: high
type: feature
ordinal: 3000
workflow_history:
  - at: '2026-12-29T15:08:02Z'
    status: To Do
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
About 135 lines, in GPUI `gpui_platform_macos/src/window.rs`. macOS currently ignores `WindowOptions::owner`.

- Attach an owned window as a child of its owner. Set its position before attaching, and make it key only if `focus` is set. Handle windows created hidden.
- Detach safely on close and drop, so closing the editor does not close or strand children unexpectedly.
- Owned windows: allowed beside a full-screen editor, no separate minimise, no full screen of their own, no native tabs, never the main window.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 The satellite stays above its editor and comes forward with it
- [ ] #2 It does not float over other apps
- [ ] #3 It follows its editor through minimise, hide and Spaces
- [ ] #4 Settings opened from a satellite appears on top
<!-- AC:END -->
