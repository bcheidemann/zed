---
id: TASK-4
title: Keep menu items enabled while a satellite has focus
status: Done
assignee: []
created_date: '2026-12-29T15:08:02Z'
updated_date: '2026-12-29T17:13:36Z'
field_updated_at:
  status: '2026-12-29T17:13:36.555Z'
  content: '2026-12-29T17:13:36.555Z'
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
  - at: '2026-12-29T16:08:12Z'
    from: To Do
    status: In Progress
  - at: '2026-12-29T17:13:36Z'
    from: In Progress
    status: Done
    checked: {ac: [1]}
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
About 55 lines plus tests. Menu validation asks only the focused window (GPUI `gpui/src/app/actions.rs`), so actions that a satellite forwards to the editor will probably show as disabled. Add an availability hook in GPUI core next to `Window::on_unhandled_action`, and answer it from the editor window using the same exclusions as `forward_to_editor` in `hosting.rs`.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Save, dock toggles and Command Palette are enabled and work with a satellite focused
<!-- AC:END -->

## Comments

<!-- COMMENTS:BEGIN -->
created: 2026-12-29T16:08:12Z

---

Written and tested on Linux: Window::on_unhandled_action_availability in GPUI, answered from the editor window in hosting.rs. The real menu bar has not been tried.

---

created: 2026-12-29T17:13:36Z

---

Tried by Ben from the macOS menu bar with a satellite focused: Save, dock toggles and Command Palette work.

---
<!-- COMMENTS:END -->
