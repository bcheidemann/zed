---
id: TASK-6
title: Fix macOS-specific satellite behaviour in Zed
status: In Progress
assignee: []
created_date: '2026-12-29T15:08:03Z'
updated_date: '2026-12-29T17:13:50Z'
field_updated_at:
  status: '2026-12-29T16:08:13.283Z'
  content: '2026-12-29T17:13:50.487Z'
labels:
  - macos
milestone: m-0
dependencies:
  - TASK-3
documentation:
  - doc-1
priority: medium
type: bug
ordinal: 6000
workflow_history:
  - at: '2026-12-29T15:08:03Z'
    status: To Do
  - at: '2026-12-29T16:08:13Z'
    from: To Do
    status: In Progress
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
About 60 lines plus tests.

- Opening a satellite clears its tabbing identifier, which turns off native window tabbing for the whole app. Fix this in the GPUI macOS window code, and keep satellites out of the retagging in `crates/platform_title_bar/src/system_window_tabs.rs`.
- Finder, Dock, CLI opens and notifications can treat a focused satellite as if it were not part of an editor window. Map it to its owner with `editor_window_for` (see `crates/zed/src/zed/open_listener.rs` and the notification code in `crates/workspace`).
- Try Cmd-W in a satellite. On Linux, Ctrl-W only reaches an editor tab on the third press, which was accepted as fine. Ask before changing it.
- Optionally add View menu entries for moving panels out and back.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 Native window tabbing still works with a satellite open
- [ ] #2 Finder, Dock and CLI opens reach the right editor window
<!-- AC:END -->

## Comments

<!-- COMMENTS:BEGIN -->
created: 2026-12-29T16:08:13Z

---

Written, not run on macOS. Finder, Dock, CLI, recent projects, toasts and resource approvals now map a satellite to its editor window. Cmd-W is unchanged and still has to be tried. The optional View menu entries were left out to keep the upstream diff small.

---

created: 2026-12-29T17:13:37Z

---

A native GPUI test covers that opening an owned window leaves native tabs on for the app. Not tried by hand: tabs with a satellite open, and Finder, Dock and CLI opens. Ben tried Cmd-W in a satellite and asked for no change.

---

created: 2026-12-29T17:13:50Z

---

Correction: Ben reported Cmd-W in a satellite as working. It was not discussed further, so its behaviour is unchanged rather than decided.

---
<!-- COMMENTS:END -->
