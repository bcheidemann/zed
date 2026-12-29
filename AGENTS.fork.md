# Fork guidelines

This repository is a fork of [zed-industries/zed](https://github.com/zed-industries/zed) that keeps pulling upstream changes. These rules add to `AGENTS.md` and take precedence over it where they differ.

## Keep upstream merges easy

Every line that differs from upstream is a potential conflict. Before writing code, ask whether the change will conflict when upstream is next merged, and whether it can be written to reduce that risk.

* Put fork logic in new files or modules, and hook into upstream files with as few, as small and as additive changes as possible. This overrides the preference in `AGENTS.md` for adding to existing files.
* Do not reformat, rename, move or reorder upstream code, and do not tidy or refactor it in passing.
* Avoid changing upstream signatures that have many callers. Add a new method or a default trait method instead.
* Before finishing, review your diff to upstream files and shrink anything that could be smaller.

## Comments

* If no comment is needed, do not add one.
* Comment only to explain non-obvious code or to warn of a footgun, and keep it short.
* Do not put the rationale for an implementation or the alternatives considered in code comments. Add them as a comment on the backlog task instead, with `npm run backlog -- task edit TASK-1 --comment "..."`.

## Do not build what upstream will build

Do not make changes that the Zed team is going to implement, such as adapting to a newer GPUI or other dependency, or a fix or feature that upstream already has planned or in progress. These are certain to conflict.

If such a change seems necessary or the most reasonable approach, or you do not know how to proceed without it, stop and get confirmation from the user before making it. Say what it is, why it is needed, how large it is and what the alternatives are.

The same applies when a task turns out much larger than expected. Give delegated agents the same limit.

## Dependencies on forks

GPUI comes from [bcheidemann/gpui](https://github.com/bcheidemann/gpui), pinned by revision in the root `Cargo.toml`.

* Keep that fork based on the GPUI revision that upstream Zed uses. Do not move it to a newer upstream GPUI ahead of Zed.
* Make GPUI changes in a PR to the fork's `ben/main`, then update the pinned revision here.

## Pull requests

Open PRs in `bcheidemann/zed` against `ben/main`, never against `zed-industries/zed` unless the user asks.

## Documentation

* Keep docs short and high level. Leave out edge cases, implementation details and anything the reader does not need.
* `FEATURES.md` has one bullet of at most three sentences per feature. Edit it only when a feature is added, removed or fundamentally changed.
* Do not add review markers or other notices to `README.md`. This overrides the hard rule in `AGENTS.md`.

## Backlog

Planned work is tracked with [Backlog.md](https://github.com/MrLesk/Backlog.md) in `backlog/`. Run `npm install` once, then use the local copy:

```sh
npm run backlog -- task list --plain
npm run backlog -- task TASK-1 --plain
```

* Before picking up a task, read it, the documents it links and check that its dependencies are done.
* Create and update tasks through the CLI rather than by editing the files. `npm run backlog -- task edit --help` lists the options.
* Keep the task you are working on current: set it to `In Progress` when you start, record results in it, and set it to `Done` only when its acceptance criteria are met.
