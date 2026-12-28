//! Hosting dock panels in their own OS windows ("satellites").
//!
//! A popped out panel stays registered with its dock, so lookups such as
//! [`Workspace::panel`] keep working, but it is never the dock's active panel.
//! Its views are pinned to the satellite, so their callbacks receive the
//! satellite's `Window`. Workspace operations that need the editor window's
//! `Window` go through [`update_in_editor_window`].

use std::{
    any::TypeId,
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

use collections::{HashMap, HashSet};
use gpui::{
    Action, AnyView, AnyWindowHandle, App, Bounds, Context, Entity, EntityId, FocusHandle,
    Focusable, Global, MouseButton, Render, Subscription, WeakEntity, Window, WindowBounds,
    WindowHandle, WindowId, WindowKind, actions, size,
};
use ui::{Tooltip, prelude::*};
use util::ResultExt as _;

use crate::{
    CloseWindow, ModalLayer, Panel, PanelHandle, ToastLayer, Workspace, client_side_decorations,
};

actions!(
    workspace,
    [
        /// Moves the focused panel into its own window.
        MovePanelToWindow,
        /// Moves panels that have their own window back into their dock.
        MovePanelToDock,
    ]
);

/// A panel that can be shown in its own window.
///
/// Opt in with [`Workspace::register_hostable_panel`].
pub trait Hostable: Panel {
    /// Views of the panel that it did not create itself. The panel and every
    /// entity it created, directly or indirectly, move with it already. This is
    /// queried again while the panel is hosted.
    fn view_entities(&self, _cx: &App) -> Vec<EntityId> {
        Vec::new()
    }
}

/// The panels that currently live outside their dock, shared with the docks.
pub(crate) type PoppedOutPanels = Rc<RefCell<HashSet<EntityId>>>;

type ViewLister = Rc<dyn Fn(&AnyView, &App) -> Vec<EntityId>>;

#[derive(Default)]
pub(crate) struct Hosting {
    view_listers: HashMap<TypeId, ViewLister>,
    pub(crate) popped_out: PoppedOutPanels,
    panels: HashMap<EntityId, HostedPanel>,
    /// Set whenever a satellite is brought forward, so that forwarding an action
    /// does not then bring the editor window in front of it.
    activated_satellite: bool,
}

struct HostedPanel {
    panel: Arc<dyn PanelHandle>,
    view_lister: ViewLister,
    editor_window: AnyWindowHandle,
    bounds: Rc<Cell<Option<WindowBounds>>>,
    state: SatelliteState,
}

enum SatelliteState {
    Hidden,
    Opening,
    Shown(Satellite),
}

struct Satellite {
    window: WindowHandle<SatelliteWindow>,
    view_id: EntityId,
    modal_layer: Entity<ModalLayer>,
    toast_layer: Entity<ToastLayer>,
    _release_subscription: Subscription,
}

#[derive(Default)]
struct SatelliteOwners(HashMap<WindowId, AnyWindowHandle>);

impl Global for SatelliteOwners {}

/// The editor window that owns `window` if it is a satellite, otherwise `window`.
pub fn editor_window_for(window: AnyWindowHandle, cx: &App) -> AnyWindowHandle {
    cx.try_global::<SatelliteOwners>()
        .and_then(|owners| owners.0.get(&window.window_id()).copied())
        .unwrap_or(window)
}

/// Runs `update` against the editor window, whichever window the caller is in.
pub fn in_editor_window<R>(
    window: &mut Window,
    cx: &mut App,
    update: impl FnOnce(&mut Window, &mut App) -> R,
) -> anyhow::Result<R> {
    let editor_window = editor_window_for(window.window_handle(), cx);
    if editor_window == window.window_handle() {
        Ok(update(window, cx))
    } else {
        editor_window.update(cx, |_, window, cx| update(window, cx))
    }
}

/// [`update_in_editor_window`], also bringing the editor window forward so that
/// the user sees what was opened there.
pub fn reveal_in_editor_window<R>(
    workspace: &WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut App,
    update: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) -> R,
) -> anyhow::Result<R> {
    let from_satellite = editor_window_for(window.window_handle(), cx) != window.window_handle();
    update_in_editor_window(workspace, window, cx, |workspace, window, cx| {
        if from_satellite {
            window.activate_window();
        }
        update(workspace, window, cx)
    })
}

/// Runs `update` in the window that shows `view`. A view in a satellite is often
/// driven from the editor window, where focusing it or opening its menus would
/// do nothing. Runs immediately unless that takes another window.
pub fn update_where_hosted(
    view: EntityId,
    window: &mut Window,
    cx: &mut App,
    update: impl FnOnce(&mut Window, &mut App) + 'static,
) {
    let satellite = cx.pinned_window(view).filter(|pinned| {
        *pinned != window.window_handle() && editor_window_for(*pinned, cx) != *pinned
    });
    let Some(satellite) = satellite else {
        update(window, cx);
        return;
    };
    cx.defer(move |cx| {
        satellite
            .update(cx, |_, window, cx| update(window, cx))
            .log_err();
    });
}

/// Focuses `focus_handle` in the window that shows `view`.
pub fn focus_where_hosted(
    focus_handle: &FocusHandle,
    view: EntityId,
    window: &mut Window,
    cx: &mut App,
) {
    let focus_handle = focus_handle.clone();
    update_where_hosted(view, window, cx, move |window, cx| {
        focus_handle.focus(window, cx)
    });
}

/// Whether the user is in `window`, its editor window or one of that window's
/// satellites. Satellites stay with their editor, so both are on screen.
pub fn is_editor_or_satellite_active(window: &Window, cx: &App) -> bool {
    window.is_window_active()
        || cx.try_global::<SatelliteOwners>().is_some_and(|owners| {
            !owners.0.is_empty()
                && cx.active_window().is_some_and(|active| {
                    editor_window_for(active, cx) == editor_window_for(window.window_handle(), cx)
                })
        })
}

/// Updates the workspace with the editor window, whichever window the caller is
/// in. Panels use this for anything that opens, focuses or lays out workspace
/// content, so that it also works while they are in their own window.
pub fn update_in_editor_window<R>(
    workspace: &WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut App,
    update: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) -> R,
) -> anyhow::Result<R> {
    let editor_window = editor_window_for(window.window_handle(), cx);
    if editor_window == window.window_handle() {
        workspace.update(cx, |workspace, cx| update(workspace, window, cx))
    } else {
        editor_window.update(cx, |_, window, cx| {
            workspace.update(cx, |workspace, cx| update(workspace, window, cx))
        })?
    }
}

pub(crate) fn init(cx: &mut App) {
    cx.observe_new(|workspace: &mut Workspace, _, _| {
        workspace.register_action_renderer(|div, workspace, _, cx| {
            let can_pop_out = workspace.all_docks().iter().any(|dock| {
                dock.read(cx).panels().any(|panel| {
                    !workspace.is_popped_out(panel.panel_id())
                        && workspace.is_hostable(panel.as_ref())
                })
            });
            div.when(can_pop_out, |div| {
                div.on_action(cx.listener(|workspace, _: &MovePanelToWindow, window, cx| {
                    if let Some(panel_id) = workspace.panel_to_pop_out(window, cx) {
                        workspace.pop_out_panel_by_id(panel_id, window, cx);
                    }
                }))
            })
            .when(!workspace.hosting.panels.is_empty(), |div| {
                div.on_action(cx.listener(|workspace, _: &MovePanelToDock, window, cx| {
                    let panel_ids = workspace.hosting.panels.keys().copied().collect::<Vec<_>>();
                    for panel_id in panel_ids {
                        workspace.dock_panel_by_id(panel_id, window, cx);
                    }
                }))
            })
        });
    })
    .detach();
}

impl Workspace {
    pub fn register_hostable_panel<T: Hostable>(&mut self) {
        self.hosting.view_listers.insert(
            TypeId::of::<T>(),
            Rc::new(|view: &AnyView, cx: &App| {
                view.clone()
                    .downcast::<T>()
                    .map(|panel| panel.read(cx).view_entities(cx))
                    .unwrap_or_default()
            }),
        );
    }

    pub fn is_hostable(&self, panel: &dyn PanelHandle) -> bool {
        self.hosting
            .view_listers
            .contains_key(&panel.to_any().entity_type())
    }

    pub(crate) fn is_popped_out(&self, panel_id: EntityId) -> bool {
        self.hosting.panels.contains_key(&panel_id)
    }

    pub(crate) fn popped_out_panels(&self) -> impl Iterator<Item = &Arc<dyn PanelHandle>> {
        self.hosting.panels.values().map(|hosted| &hosted.panel)
    }

    pub(crate) fn popped_out_panel<T: Panel>(&self) -> Option<Arc<dyn PanelHandle>> {
        self.popped_out_panels()
            .find(|panel| panel.to_any().downcast::<T>().is_ok())
            .cloned()
    }

    /// The window showing the panel's satellite, if it is popped out and visible.
    pub fn satellite_window<T: Panel>(&self) -> Option<AnyWindowHandle> {
        let panel_id = self.popped_out_panel::<T>()?.panel_id();
        match &self.hosting.panels.get(&panel_id)?.state {
            SatelliteState::Shown(satellite) => Some(satellite.window.into()),
            SatelliteState::Hidden | SatelliteState::Opening => None,
        }
    }

    /// Views watching for what the user can see observe the `MultiWorkspace`,
    /// but those in a satellite do not learn that the editor window was activated.
    pub(crate) fn notify_hosted_panels_of_activation(&mut self, cx: &mut Context<Self>) {
        if self.hosting.panels.is_empty() {
            return;
        }
        if let Some(multi_workspace) = self.multi_workspace().cloned() {
            cx.defer(move |cx| {
                multi_workspace.update(cx, |_, cx| cx.notify()).log_err();
            });
        }
    }

    pub fn is_panel_popped_out<T: Panel>(&self) -> bool {
        self.popped_out_panel::<T>().is_some()
    }

    /// Moves the panel into its own window. `window` must be the editor window.
    pub fn pop_out_panel<T: Panel>(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(panel) = self.panel::<T>(cx) {
            self.pop_out_panel_by_id(panel.entity_id(), window, cx);
        }
    }

    pub(crate) fn pop_out_panel_by_id(
        &mut self,
        panel_id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_popped_out(panel_id) {
            self.show_hosted_panel(panel_id, true, window, cx);
            return;
        }
        let Some((dock, panel)) = self.all_docks().into_iter().find_map(|dock| {
            let panel = dock.read(cx).panel_for_id(panel_id)?.clone();
            Some((dock.clone(), panel))
        }) else {
            return;
        };
        let Some(view_lister) = self
            .hosting
            .view_listers
            .get(&panel.to_any().entity_type())
            .cloned()
        else {
            return;
        };

        let had_focus = panel.panel_focus_handle(cx).contains_focused(window, cx);
        if panel.is_zoomed(window, cx) {
            panel.set_zoomed(false, window, cx);
        }
        self.hosting.popped_out.borrow_mut().insert(panel_id);
        dock.update(cx, |dock, cx| dock.release_panel(panel_id, window, cx));
        self.hosting.panels.insert(
            panel_id,
            HostedPanel {
                panel,
                view_lister,
                editor_window: window.window_handle(),
                bounds: Rc::default(),
                state: SatelliteState::Hidden,
            },
        );
        if had_focus {
            self.active_pane().focus_handle(cx).focus(window, cx);
        }
        self.show_hosted_panel(panel_id, true, window, cx);
        self.serialize_workspace(window, cx);
        cx.notify();
    }

    /// Returns a popped out panel to its dock and opens it there.
    pub fn dock_panel<T: Panel>(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(panel) = self.popped_out_panel::<T>() {
            self.dock_panel_by_id(panel.panel_id(), window, cx);
        }
    }

    pub(crate) fn dock_panel_by_id(
        &mut self,
        panel_id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor_window) = self
            .hosting
            .panels
            .get(&panel_id)
            .map(|hosted| hosted.editor_window)
        else {
            return;
        };
        if window.window_handle() != editor_window {
            let workspace = cx.weak_entity();
            cx.defer(move |cx| {
                editor_window
                    .update(cx, |_, window, cx| {
                        workspace.update(cx, |workspace, cx| {
                            workspace.dock_panel_by_id(panel_id, window, cx)
                        })
                    })
                    .and_then(|result| result)
                    .log_err();
            });
            return;
        }

        let Some(hosted) = self.hosting.panels.remove(&panel_id) else {
            return;
        };
        self.hosting.popped_out.borrow_mut().remove(&panel_id);
        pin_views(&hosted.panel, &hosted.view_lister, editor_window, cx);
        if let SatelliteState::Shown(satellite) = hosted.state {
            satellite
                .window
                .update(cx, |_, window, _| window.remove_window())
                .log_err();
        }

        for dock in self.all_docks() {
            dock.update(cx, |dock, cx| {
                if let Some(index) = dock.panel_index_for_id(panel_id) {
                    dock.activate_panel(index, window, cx);
                    dock.set_open(true, window, cx);
                }
            });
        }
        window.activate_window();
        hosted.panel.activation_focus_handle(cx).focus(window, cx);
        self.serialize_workspace(window, cx);
        cx.notify();
    }

    /// Opens the panel's satellite if it is hidden, and if `focus` is set brings
    /// it forward. Does nothing for a docked panel.
    pub(crate) fn show_hosted_panel(
        &mut self,
        panel_id: EntityId,
        focus: bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(hosted) = self.hosting.panels.get_mut(&panel_id) else {
            return;
        };
        match &hosted.state {
            SatelliteState::Opening => {
                self.hosting.activated_satellite = true;
            }
            SatelliteState::Hidden => {
                hosted.state = SatelliteState::Opening;
                self.hosting.activated_satellite = true;
                let workspace = cx.entity();
                // Opening a window draws it immediately, which reads the workspace.
                cx.defer(move |cx| open_satellite(workspace, panel_id, cx));
            }
            SatelliteState::Shown(satellite) => {
                if !focus {
                    return;
                }
                self.hosting.activated_satellite = true;
                let focus_handle = hosted.panel.activation_focus_handle(cx);
                let satellite = satellite.window;
                // Deferred because the caller may be running in the editor
                // window on behalf of the satellite, which is then busy.
                cx.defer(move |cx| {
                    satellite
                        .update(cx, |_, window, cx| {
                            window.activate_window();
                            window.focus(&focus_handle, cx);
                        })
                        .log_err();
                });
            }
        }
    }

    /// Closes the panel's satellite. The panel stays popped out.
    pub(crate) fn hide_hosted_panel(
        &mut self,
        panel_id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(hosted) = self.hosting.panels.get_mut(&panel_id) else {
            return;
        };
        match std::mem::replace(&mut hosted.state, SatelliteState::Hidden) {
            SatelliteState::Shown(satellite) => {
                update_window_maybe_current(satellite.window.into(), window, cx, |window, _| {
                    window.remove_window()
                });
                self.satellite_closed(panel_id, cx);
            }
            SatelliteState::Hidden | SatelliteState::Opening => {}
        }
    }

    /// Closes every satellite of this workspace, for when it leaves its window.
    pub(crate) fn close_satellites(&mut self, cx: &mut Context<Self>) {
        let panel_ids = self.hosting.panels.keys().copied().collect::<Vec<_>>();
        for panel_id in panel_ids {
            let Some(hosted) = self.hosting.panels.get_mut(&panel_id) else {
                continue;
            };
            if let SatelliteState::Shown(satellite) =
                std::mem::replace(&mut hosted.state, SatelliteState::Hidden)
            {
                satellite
                    .window
                    .update(cx, |_, window, _| window.remove_window())
                    .log_err();
                self.satellite_closed(panel_id, cx);
            }
        }
    }

    /// Drops all hosting state for a panel that is being removed altogether.
    pub(crate) fn forget_hosted_panel(
        &mut self,
        panel_id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hide_hosted_panel(panel_id, window, cx);
        self.hosting.panels.remove(&panel_id);
        self.hosting.popped_out.borrow_mut().remove(&panel_id);
    }

    /// Whether the user is in the panel's satellite, with the panel focused.
    pub(crate) fn is_hosted_panel_focused(
        &self,
        panel_id: EntityId,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let Some(hosted) = self.hosting.panels.get(&panel_id) else {
            return false;
        };
        let SatelliteState::Shown(satellite) = &hosted.state else {
            return false;
        };
        let focus_handle = hosted.panel.panel_focus_handle(cx);
        update_window_maybe_current(satellite.window.into(), window, cx, |window, cx| {
            window.is_window_active() && focus_handle.contains_focused(window, cx)
        })
        .unwrap_or(false)
    }

    /// Returns focus to the editor after the user toggled away from a satellite.
    pub(crate) fn focus_editor_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editor_window = editor_window_for(window.window_handle(), cx);
        let focus_handle = self.active_pane().focus_handle(cx);
        update_window_maybe_current(editor_window, window, cx, |window, cx| {
            window.activate_window();
            focus_handle.focus(window, cx);
        });
    }

    /// The modal layer of the satellite `window`, or else the workspace's own.
    pub(crate) fn modal_layer_for(&self, window: &Window) -> &Entity<ModalLayer> {
        self.satellite_for(window.window_handle())
            .map_or(&self.modal_layer, |satellite| &satellite.modal_layer)
    }

    /// The toast layer of the satellite the user is in, or else the workspace's own.
    pub(crate) fn active_toast_layer(&self, cx: &App) -> &Entity<ToastLayer> {
        cx.active_window()
            .and_then(|window| self.satellite_for(window))
            .map_or(&self.toast_layer, |satellite| &satellite.toast_layer)
    }

    fn satellite_for(&self, window: AnyWindowHandle) -> Option<&Satellite> {
        self.hosting
            .panels
            .values()
            .find_map(|hosted| match &hosted.state {
                SatelliteState::Shown(satellite)
                    if satellite.window.window_id() == window.window_id() =>
                {
                    Some(satellite)
                }
                _ => None,
            })
    }

    fn panel_to_pop_out(&self, window: &Window, cx: &App) -> Option<EntityId> {
        let hostable = |panel: &&Arc<dyn PanelHandle>| self.is_hostable(panel.as_ref());
        let docks = self.all_docks();
        let visible = docks
            .iter()
            .filter_map(|dock| dock.read(cx).visible_panel())
            .filter(hostable);
        let focused = visible
            .clone()
            .find(|panel| panel.panel_focus_handle(cx).contains_focused(window, cx));
        focused
            .or_else(|| visible.clone().next())
            .map(|panel| panel.panel_id())
    }

    fn satellite_opened(
        &mut self,
        panel_id: EntityId,
        panel: &Arc<dyn PanelHandle>,
        view_lister: &ViewLister,
        editor_window: AnyWindowHandle,
        window: anyhow::Result<WindowHandle<SatelliteWindow>>,
        cx: &mut Context<Self>,
    ) {
        let opening = self
            .hosting
            .panels
            .get(&panel_id)
            .is_some_and(|hosted| matches!(hosted.state, SatelliteState::Opening));
        let satellite = window.and_then(|window| {
            let view = window.entity(cx)?;
            Ok((window, view))
        });
        match satellite {
            Ok((window, view)) if opening => {
                let view_id = view.entity_id();
                let release_subscription = cx.observe_release(&view, move |workspace, _, cx| {
                    let Some(hosted) = workspace.hosting.panels.get_mut(&panel_id) else {
                        return;
                    };
                    if let SatelliteState::Shown(satellite) = &hosted.state
                        && satellite.view_id == view_id
                    {
                        hosted.state = SatelliteState::Hidden;
                        workspace.satellite_closed(panel_id, cx);
                    }
                });
                let view = view.read(cx);
                let satellite = Satellite {
                    window,
                    view_id,
                    modal_layer: view.modal_layer.clone(),
                    toast_layer: view.toast_layer.clone(),
                    _release_subscription: release_subscription,
                };
                if let Some(hosted) = self.hosting.panels.get_mut(&panel_id) {
                    hosted.state = SatelliteState::Shown(satellite);
                }
            }
            Ok((window, _)) => {
                // Hidden or docked while the window was opening. Opening it pinned
                // the views to it, so give them back.
                window
                    .update(cx, |_, window, _| window.remove_window())
                    .log_err();
                if self.is_popped_out(panel_id) {
                    self.satellite_closed(panel_id, cx);
                } else {
                    pin_views(panel, view_lister, editor_window, cx);
                }
            }
            Err(error) => {
                log::error!("failed to open a panel window: {error:#}");
                // Docked is the fallback when a panel cannot be hosted.
                let Some(editor_window) = self
                    .hosting
                    .panels
                    .get(&panel_id)
                    .map(|hosted| hosted.editor_window)
                else {
                    return;
                };
                let workspace = cx.weak_entity();
                cx.defer(move |cx| {
                    editor_window
                        .update(cx, |_, window, cx| {
                            workspace.update(cx, |workspace, cx| {
                                workspace.dock_panel_by_id(panel_id, window, cx)
                            })
                        })
                        .and_then(|result| result)
                        .log_err();
                });
            }
        }
    }

    fn satellite_closed(&mut self, panel_id: EntityId, cx: &mut Context<Self>) {
        let workspace = cx.weak_entity();
        cx.defer(move |cx| {
            let Some(workspace) = workspace.upgrade() else {
                return;
            };
            let Some(hosted) = workspace.read(cx).hosting.panels.get(&panel_id) else {
                return;
            };
            if !matches!(hosted.state, SatelliteState::Hidden) {
                return;
            }
            let editor_window = hosted.editor_window;
            let panel = hosted.panel.clone();
            let view_lister = hosted.view_lister.clone();
            pin_views(&panel, &view_lister, editor_window, cx);
            // The editor window is gone when the satellite closed along with it.
            editor_window
                .update(cx, |_, window, cx| panel.set_active(false, window, cx))
                .ok();
        });
    }
}

fn view_ids(panel: &Arc<dyn PanelHandle>, view_lister: &ViewLister, cx: &App) -> Vec<EntityId> {
    let mut view_ids = view_lister(&panel.to_any(), cx);
    view_ids.push(panel.panel_id());
    view_ids
}

// Panel entities are pinned as trees, so that what they create follows them.
fn pin_views(
    panel: &Arc<dyn PanelHandle>,
    view_lister: &ViewLister,
    window: AnyWindowHandle,
    cx: &mut App,
) {
    for entity_id in view_ids(panel, view_lister, cx) {
        cx.pin_entity_tree(entity_id, window);
    }
}

fn update_window_maybe_current<R>(
    target: AnyWindowHandle,
    window: &mut Window,
    cx: &mut App,
    update: impl FnOnce(&mut Window, &mut App) -> R,
) -> Option<R> {
    if target == window.window_handle() {
        Some(update(window, cx))
    } else {
        target
            .update(cx, |_, window, cx| update(window, cx))
            .log_err()
    }
}

fn open_satellite(workspace: Entity<Workspace>, panel_id: EntityId, cx: &mut App) {
    let Some(hosted) = workspace.read(cx).hosting.panels.get(&panel_id) else {
        return;
    };
    if !matches!(hosted.state, SatelliteState::Opening) {
        return;
    }
    let panel = hosted.panel.clone();
    let view_lister = hosted.view_lister.clone();
    let editor_window = hosted.editor_window;
    let bounds = hosted.bounds.clone();
    let build_window_options = workspace.read(cx).app_state().build_window_options;

    let Ok((window_bounds, default_width)) = editor_window.update(cx, |_, window, cx| {
        (window.viewport_size(), panel.default_size(window, cx))
    }) else {
        return;
    };
    let mut options = build_window_options(None, cx);
    let minimum_size = size(px(300.), px(240.));
    options.window_bounds = Some(bounds.get().unwrap_or_else(|| {
        WindowBounds::Windowed(Bounds::centered(
            None,
            size(default_width.max(px(480.)), window_bounds.height),
            cx,
        ))
    }));
    options.window_min_size = Some(minimum_size);
    options.kind = WindowKind::Normal;
    options.focus = true;
    options.show = true;
    options.owner = Some(editor_window);
    if let Some(titlebar) = options.titlebar.as_mut() {
        titlebar.title = Some(panel.persistent_name().into());
    }

    let open_window = cx.open_window(options, {
        let workspace = workspace.clone();
        let panel = panel.clone();
        let view_lister = view_lister.clone();
        move |window, cx| {
            let satellite = cx.new(|cx| {
                SatelliteWindow::new(
                    &workspace,
                    editor_window,
                    panel.clone(),
                    view_lister.clone(),
                    bounds,
                    window,
                    cx,
                )
            });
            window.on_unhandled_action({
                let workspace = workspace.downgrade();
                move |action, _, cx| {
                    if forward_to_editor(&workspace, editor_window, action, cx) {
                        cx.stop_propagation();
                    }
                }
            });
            panel.set_active(true, window, cx);
            panel.activation_focus_handle(cx).focus(window, cx);
            window.activate_window();
            satellite
        }
    });

    let workspace = workspace.downgrade();
    cx.spawn(async move |cx| {
        let window = open_window.await;
        cx.update(|cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.satellite_opened(
                    panel_id,
                    &panel,
                    &view_lister,
                    editor_window,
                    window,
                    cx,
                )
            })
        })
        .log_err();
    })
    .detach();
}

/// Runs an action the satellite could not handle in the editor window, and
/// brings that window forward. Returns false if the editor window cannot
/// handle it either.
fn forward_to_editor(
    workspace: &WeakEntity<Workspace>,
    editor_window: AnyWindowHandle,
    action: &dyn Action,
    cx: &mut App,
) -> bool {
    // Navigation and text editing only ever make sense where the user is.
    let name = action.name();
    if name.starts_with("menu::") || name.starts_with("editor::") {
        return false;
    }
    let action = action.boxed_clone();
    let workspace = workspace.clone();
    editor_window
        .update(cx, |_, window, cx| {
            if !window.is_action_available(action.as_ref(), cx) {
                return false;
            }
            workspace
                .update(cx, |workspace, _| {
                    workspace.hosting.activated_satellite = false
                })
                .log_err();
            window.dispatch_action(action, cx);
            window.defer(cx, move |window, cx| {
                let activated_satellite = workspace
                    .read_with(cx, |workspace, _| workspace.hosting.activated_satellite)
                    .unwrap_or(false);
                if !activated_satellite {
                    window.activate_window();
                }
            });
            true
        })
        .unwrap_or(false)
}

/// The root view of a window that hosts a panel outside its editor window.
pub struct SatelliteWindow {
    workspace: WeakEntity<Workspace>,
    editor_window: AnyWindowHandle,
    panel: Arc<dyn PanelHandle>,
    view_lister: ViewLister,
    pinned: HashSet<EntityId>,
    bounds: Rc<Cell<Option<WindowBounds>>>,
    modal_layer: Entity<ModalLayer>,
    toast_layer: Entity<ToastLayer>,
    focus_handle: FocusHandle,
    _subscriptions: [Subscription; 3],
}

impl SatelliteWindow {
    fn new(
        workspace: &Entity<Workspace>,
        editor_window: AnyWindowHandle,
        panel: Arc<dyn PanelHandle>,
        view_lister: ViewLister,
        bounds: Rc<Cell<Option<WindowBounds>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let window_id = window.window_handle().window_id();
        cx.default_global::<SatelliteOwners>()
            .0
            .insert(window_id, editor_window);
        cx.on_release(move |_, cx| {
            cx.default_global::<SatelliteOwners>().0.remove(&window_id);
        })
        .detach();

        let satellite = window.window_handle();
        let subscriptions = [
            // Without this an orphaned satellite would keep Zed running.
            cx.on_window_closed(move |cx, closed| {
                if closed == editor_window.window_id() {
                    cx.defer(move |cx| {
                        satellite
                            .update(cx, |_, window, _| window.remove_window())
                            .log_err();
                    });
                }
            }),
            cx.observe_release_in(workspace, window, |_, _, window, _| window.remove_window()),
            cx.observe(workspace, |_, _, cx| cx.notify()),
        ];

        let mut this = Self {
            workspace: workspace.downgrade(),
            editor_window,
            panel,
            view_lister,
            pinned: HashSet::default(),
            bounds,
            modal_layer: cx.new(|_| ModalLayer::new()),
            toast_layer: cx.new(|_| ToastLayer::new()),
            focus_handle: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.pin_new_views(window, cx);
        this
    }

    fn pin_new_views(&mut self, window: &Window, cx: &mut App) {
        for entity_id in view_ids(&self.panel, &self.view_lister, cx) {
            if self.pinned.insert(entity_id) {
                cx.pin_entity_tree(entity_id, window.window_handle());
            }
        }
    }

    fn move_to_dock(&mut self, _: &MovePanelToDock, _: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.workspace.clone();
        let editor_window = self.editor_window;
        let panel_id = self.panel.panel_id();
        cx.defer(move |cx| {
            editor_window
                .update(cx, |_, window, cx| {
                    workspace.update(cx, |workspace, cx| {
                        workspace.dock_panel_by_id(panel_id, window, cx)
                    })
                })
                .and_then(|result| result)
                .log_err();
        });
    }
}

impl Render for SatelliteWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.pin_new_views(window, cx);
        self.bounds.set(Some(window.window_bounds()));

        let ui_font = theme_settings::setup_ui_font(window, cx);
        let key_context = self
            .workspace
            .upgrade()
            .map(|workspace| workspace.read(cx).key_context(cx))
            .unwrap_or_default();
        let colors = cx.theme().colors();

        let header = h_flex()
            .id("satellite-header")
            .flex_none()
            .w_full()
            .h(ui::utils::platform_title_bar_height(window))
            .px_2()
            .justify_between()
            .border_b_1()
            .border_color(colors.border)
            .bg(colors.title_bar_background)
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
            .child(Label::new(self.panel.persistent_name()).size(LabelSize::Small))
            .child(
                h_flex()
                    .gap_1()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        IconButton::new("move-panel-to-dock", IconName::Minimize)
                            .icon_size(IconSize::Small)
                            .tooltip(Tooltip::text("Move Back to Dock"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.move_to_dock(&MovePanelToDock, window, cx)
                            })),
                    )
                    .child(
                        IconButton::new("close-satellite", IconName::Close)
                            .icon_size(IconSize::Small)
                            .tooltip(Tooltip::text("Close Window"))
                            .on_click(|_, window, _| window.remove_window()),
                    ),
            );

        client_side_decorations(
            v_flex()
                .relative()
                .size_full()
                .key_context(key_context)
                .track_focus(&self.focus_handle)
                .font(ui_font)
                .text_color(colors.text)
                .bg(colors.panel_background)
                .on_action(cx.listener(Self::move_to_dock))
                .on_action(|_: &CloseWindow, window, _| window.remove_window())
                .on_action(|sequence: &settings::ActionSequence, window, cx| {
                    for action in &sequence.0 {
                        window.dispatch_action(action.boxed_clone(), cx);
                    }
                })
                .child(header)
                .child(
                    div()
                        .key_context("Dock")
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .child(self.panel.to_any()),
                )
                .child(self.modal_layer.clone())
                .child(self.toast_layer.clone()),
            window,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use fs::FakeFs;
    use gpui::{Focusable, TestAppContext, VisualTestContext};
    use project::Project;
    use settings::SettingsStore;

    use super::*;
    use crate::{
        DockPosition, MultiWorkspace,
        dock::test::{TestPanel, ToggleTestPanel},
    };

    actions!(hosting_test, [RecordWindow]);

    impl Hostable for TestPanel {
        fn view_entities(&self, _: &App) -> Vec<EntityId> {
            self.pane.iter().map(|pane| pane.entity_id()).collect()
        }
    }

    struct TestModal(FocusHandle);

    impl gpui::EventEmitter<gpui::DismissEvent> for TestModal {}
    impl Focusable for TestModal {
        fn focus_handle(&self, _: &App) -> FocusHandle {
            self.0.clone()
        }
    }
    impl crate::ModalView for TestModal {}
    impl Render for TestModal {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().track_focus(&self.0)
        }
    }

    struct Test {
        workspace: Entity<Workspace>,
        panel: Entity<TestPanel>,
        editor: AnyWindowHandle,
        action_windows: Rc<RefCell<Vec<AnyWindowHandle>>>,
    }

    impl Test {
        async fn new(cx: &mut TestAppContext) -> Self {
            cx.update(|cx| {
                let settings = SettingsStore::test(cx);
                cx.set_global(settings);
                theme_settings::init(theme::LoadThemes::JustBase, cx);
                super::init(cx);
            });
            let project = Project::test(FakeFs::new(cx.executor()), [], cx).await;
            let window = cx.add_window(|window, cx| MultiWorkspace::test_new(project, window, cx));
            let workspace = window
                .read_with(cx, |multi_workspace, _| multi_workspace.workspace().clone())
                .unwrap();
            let action_windows = Rc::new(RefCell::new(Vec::new()));
            let panel = window
                .update(cx, |_, window, cx| {
                    workspace.update(cx, |workspace, cx| {
                        workspace.register_hostable_panel::<TestPanel>();
                        workspace.register_action({
                            let action_windows = action_windows.clone();
                            move |_, _: &RecordWindow, window, _| {
                                action_windows.borrow_mut().push(window.window_handle())
                            }
                        });
                        workspace.register_action(|workspace, _: &ToggleTestPanel, window, cx| {
                            workspace.toggle_panel_focus::<TestPanel>(window, cx);
                        });
                        let panel = cx.new(|cx| TestPanel::new(DockPosition::Right, 0, cx));
                        workspace.add_panel(panel.clone(), window, cx);
                        workspace.focus_panel::<TestPanel>(window, cx);
                        panel
                    })
                })
                .unwrap();
            cx.run_until_parked();
            Self {
                workspace,
                panel,
                editor: window.into(),
                action_windows,
            }
        }

        fn update<R>(
            &self,
            cx: &mut TestAppContext,
            update: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) -> R,
        ) -> R {
            let result = cx
                .update_window(self.editor, |_, window, cx| {
                    self.workspace
                        .update(cx, |workspace, cx| update(workspace, window, cx))
                })
                .unwrap();
            cx.run_until_parked();
            result
        }

        fn pop_out(&self, cx: &mut TestAppContext) -> AnyWindowHandle {
            self.update(cx, |workspace, window, cx| {
                workspace.pop_out_panel::<TestPanel>(window, cx)
            });
            self.satellite(cx).expect("the satellite should be open")
        }

        fn satellite(&self, cx: &mut TestAppContext) -> Option<AnyWindowHandle> {
            self.workspace
                .read_with(cx, |workspace, _| workspace.satellite_window::<TestPanel>())
        }

        fn panel_window(&self, cx: &mut TestAppContext) -> Option<AnyWindowHandle> {
            cx.update(|cx| {
                cx.with_window(self.panel.entity_id(), |window, _| window.window_handle())
            })
        }

        fn is_active(&self, window: AnyWindowHandle, cx: &mut TestAppContext) -> bool {
            cx.update_window(window, |_, window, _| window.is_window_active())
                .unwrap()
        }

        fn dispatch(&self, window: AnyWindowHandle, action: impl Action, cx: &mut TestAppContext) {
            cx.update_window(window, |_, window, cx| {
                window.dispatch_action(Box::new(action), cx)
            })
            .unwrap();
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    async fn test_pop_out_and_dock_back(cx: &mut TestAppContext) {
        let test = Test::new(cx).await;
        let satellite = test.pop_out(cx);

        assert_eq!(cx.windows().len(), 2);
        assert_eq!(test.panel_window(cx), Some(satellite));
        assert!(test.is_active(satellite, cx));
        test.update(cx, |workspace, window, cx| {
            assert!(workspace.panel::<TestPanel>(cx).is_some());
            assert!(workspace.right_dock().read(cx).active_panel().is_none());
            assert!(!workspace.right_dock().read(cx).is_open());
            workspace.toggle_dock(DockPosition::Right, window, cx);
            assert!(workspace.right_dock().read(cx).active_panel().is_none());
        });
        cx.read(|cx| assert!(test.panel.read(cx).active));

        test.dispatch(satellite, MovePanelToDock, cx);

        assert_eq!(cx.windows().len(), 1);
        assert_eq!(test.panel_window(cx), Some(test.editor));
        cx.read(|cx| assert!(test.panel.read(cx).active));
        test.update(cx, |workspace, window, cx| {
            assert!(!workspace.is_panel_popped_out::<TestPanel>());
            assert!(workspace.right_dock().read(cx).is_open());
            assert!(test.panel.focus_handle(cx).contains_focused(window, cx));
        });
    }

    #[gpui::test]
    async fn test_closing_satellite_hides_the_panel(cx: &mut TestAppContext) {
        let test = Test::new(cx).await;
        let satellite = test.pop_out(cx);

        test.dispatch(satellite, CloseWindow, cx);

        assert_eq!(cx.windows().len(), 1);
        assert_eq!(test.satellite(cx), None);
        assert_eq!(test.panel_window(cx), Some(test.editor));
        cx.read(|cx| assert!(!test.panel.read(cx).active));
        test.update(cx, |workspace, _, cx| {
            assert!(workspace.is_panel_popped_out::<TestPanel>());
            assert!(workspace.right_dock().read(cx).active_panel().is_none());
        });

        test.dispatch(test.editor, ToggleTestPanel, cx);

        let satellite = test.satellite(cx).expect("toggling should reopen it");
        assert_eq!(test.panel_window(cx), Some(satellite));
        cx.read(|cx| assert!(test.panel.read(cx).active));

        test.update(cx, |workspace, window, cx| {
            workspace.close_panel::<TestPanel>(window, cx)
        });
        assert_eq!(cx.windows().len(), 1);
        cx.read(|cx| assert!(!test.panel.read(cx).active));
    }

    #[gpui::test]
    async fn test_toggle_focus_moves_between_windows(cx: &mut TestAppContext) {
        let test = Test::new(cx).await;
        let satellite = test.pop_out(cx);

        test.dispatch(satellite, ToggleTestPanel, cx);
        assert!(test.is_active(test.editor, cx));
        assert_eq!(test.satellite(cx), Some(satellite));

        test.dispatch(test.editor, ToggleTestPanel, cx);
        assert!(test.is_active(satellite, cx));
    }

    #[gpui::test]
    async fn test_workspace_actions_are_forwarded(cx: &mut TestAppContext) {
        let test = Test::new(cx).await;
        let satellite = test.pop_out(cx);

        test.dispatch(satellite, menu::Cancel, cx);
        assert!(test.is_active(satellite, cx));

        test.dispatch(satellite, RecordWindow, cx);
        assert_eq!(*test.action_windows.borrow(), [test.editor]);
        assert!(test.is_active(test.editor, cx));
    }

    #[gpui::test]
    async fn test_modals_and_workspace_updates_from_satellite(cx: &mut TestAppContext) {
        let test = Test::new(cx).await;
        let satellite = test.pop_out(cx);
        let workspace = test.workspace.downgrade();

        cx.update_window(satellite, |_, window, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    workspace.toggle_modal(window, cx, |_, cx| TestModal(cx.focus_handle()));
                    assert!(workspace.has_active_modal(window, cx));
                    assert!(workspace.active_modal::<TestModal>(cx).is_none());
                })
                .unwrap();
            let updated_window = update_in_editor_window(&workspace, window, cx, |_, window, _| {
                window.window_handle()
            })
            .unwrap();
            assert_eq!(updated_window, test.editor);
        })
        .unwrap();
    }

    #[gpui::test]
    async fn test_views_created_while_popped_out_are_pinned(cx: &mut TestAppContext) {
        let test = Test::new(cx).await;
        let satellite = test.pop_out(cx);

        let view = test.update(cx, |workspace, window, cx| {
            let weak_workspace = cx.weak_entity();
            let project = workspace.project().clone();
            let pane = cx.new(|cx| {
                crate::Pane::new(
                    weak_workspace,
                    project,
                    Default::default(),
                    None,
                    Box::new(RecordWindow),
                    true,
                    window,
                    cx,
                )
            });
            test.panel.update(cx, |panel, cx| {
                panel.pane = Some(pane.clone());
                cx.notify();
            });
            pane
        });

        let view_window =
            cx.update(|cx| cx.with_window(view.entity_id(), |window, _| window.window_handle()));
        assert_eq!(view_window, Some(satellite));
    }

    #[gpui::test]
    async fn test_closing_the_editor_window_closes_satellites(cx: &mut TestAppContext) {
        let test = Test::new(cx).await;
        test.pop_out(cx);

        VisualTestContext::from_window(test.editor, cx).update(|window, _| window.remove_window());
        cx.run_until_parked();

        assert_eq!(cx.windows().len(), 0);
    }
}
