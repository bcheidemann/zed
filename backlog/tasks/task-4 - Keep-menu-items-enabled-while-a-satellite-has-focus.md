---
id: TASK-4
title: Keep menu items enabled while a satellite has focus
status: To Do
assignee: []
created_date: '2026-12-29T15:08:02Z'
labels:
  - macos
milestone: m-0
dependencies:
  - TASK-1
documentation:
  - doc-1
priority: medium
type: bug
ordinal: 4000
workflow_history:
  - at: '2026-12-29T15:08:02Z'
    status: To Do
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
About 55 lines plus tests. Menu validation asks only the focused window (GPUI `gpui/src/app/actions.rs`), so actions that a satellite forwards to the editor will probably show as disabled. Add an availability hook in GPUI core next to `Window::on_unhandled_action`, and answer it from the editor window using the same exclusions as `forward_to_editor` in `hosting.rs`.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 Save, dock toggles and Command Palette are enabled and work with a satellite focused
<!-- AC:END -->
