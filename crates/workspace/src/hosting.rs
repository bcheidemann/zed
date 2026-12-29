//! Hosting dock panels in their own OS windows ("satellites").
//!
//! A popped out panel stays registered with its dock, so lookups such as
//! [`Workspace::panel`] keep working, but it is never the dock's active panel.
//! Its views are pinned to the satellite, so their callbacks receive the
//! satellite's `Window`. Workspace operations that need the editor window's
//! `Window` go through [`update_in_editor_window`].
//!
//! Placement belongs to the editor window: every workspace in the window keeps
//! the same panels popped out, and a satellite shows the panel of whichever
//! workspace is displayed. Each project also remembers how it was last shown,
//! which a window without a placement of its own adopts.

use std::{any::TypeId, cell::RefCell, collections::BTreeSet, rc::Rc, sync::Arc, time::Duration};

use collections::{HashMap, HashSet};
use db::kvp::KeyValueStore;
use gpui::{
    Action, AnyElement, AnyView, AnyWindowHandle, App, Bounds, Context, Decorations, Entity,
    EntityId, FocusHandle, Focusable, Global, MouseButton, PlatformDisplay, Render, Subscription,
    Task, WeakEntity, Window, WindowBounds, WindowHandle, WindowId, WindowKind, actions, point,
    size,
};
use serde::{Deserialize, Serialize};
use theme::{CLIENT_SIDE_DECORATION_ROUNDING, ClientDecorationsExt as _};
use ui::{Tooltip, prelude::*};
use util::ResultExt as _;
use uuid::Uuid;

use crate::{
    CloseWindow, ModalLayer, MultiWorkspace, Panel, PanelHandle, ToastLayer, Workspace,
    client_side_decorations, dispatch_action_sequence, path_list::PathList,
    persistence::model::SerializedSatellite, toggle_full_screen,
};
use zed_actions::{Minimize, ToggleFullScreen, Zoom};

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
    /// Set when the panel renders a [`PanelWindowButton`] itself, so that its
    /// satellite's title bar does not offer the same thing again.
    const HAS_WINDOW_BUTTON: bool = false;

    /// Views of the panel that it did not create itself. The panel and every
    /// entity it created, directly or indirectly, move with it already. This is
    /// queried again while the panel is hosted.
    fn view_entities(&self, _cx: &App) -> Vec<EntityId> {
        Vec::new()
    }
}

/// The panels of a workspace that currently live outside their dock, shared with
/// the docks.
pub(crate) type PoppedOutPanels = Rc<RefCell<HashMap<EntityId, Arc<dyn PanelHandle>>>>;

type ViewLister = Rc<dyn Fn(&AnyView, &App) -> Vec<EntityId>>;

#[derive(Clone)]
struct HostableType {
    view_lister: ViewLister,
    has_window_button: bool,
}

/// Renders a title bar holding the given children.
pub type SatelliteTitleBar = Box<dyn Fn(Vec<AnyElement>, &mut App) -> AnyElement>;

struct SatelliteTitleBarBuilder(fn(&mut App) -> SatelliteTitleBar);

impl Global for SatelliteTitleBarBuilder {}

/// Sets how satellites build their title bar. The platform title bar lives in a
/// crate that depends on this one, so it has to be handed in.
pub fn set_satellite_title_bar(build: fn(&mut App) -> SatelliteTitleBar, cx: &mut App) {
    cx.set_global(SatelliteTitleBarBuilder(build));
}

/// A toolbar button that moves a hostable panel into its own window, or back
/// into its dock. Renders nothing for other panels.
#[derive(IntoElement)]
pub struct PanelWindowButton {
    workspace: WeakEntity<Workspace>,
    panel_id: EntityId,
}

impl PanelWindowButton {
    pub fn new(workspace: WeakEntity<Workspace>, panel_id: EntityId) -> Self {
        Self {
            workspace,
            panel_id,
        }
    }
}

impl RenderOnce for PanelWindowButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            workspace,
            panel_id,
        } = self;
        let state = workspace.upgrade().and_then(|workspace| {
            let workspace = workspace.read(cx);
            if workspace.is_popped_out(panel_id) {
                return Some(true);
            }
            workspace
                .all_docks()
                .into_iter()
                .find_map(|dock| dock.read(cx).panel_for_id(panel_id))
                .filter(|panel| workspace.is_hostable(panel.as_ref()))
                .map(|_| false)
        });
        let Some(is_popped_out) = state else {
            return gpui::Empty.into_any_element();
        };
        let (icon, label, action): (_, _, Box<dyn Action>) = if is_popped_out {
            (
                IconName::ThisWindow,
                "Move Back to Dock",
                Box::new(MovePanelToDock),
            )
        } else {
            (
                IconName::ArrowUpRight,
                "Move to New Window",
                Box::new(MovePanelToWindow),
            )
        };
        IconButton::new("toggle-panel-window", icon)
            .icon_size(IconSize::Small)
            .aria_label(label)
            .tooltip(move |_, cx| Tooltip::for_action(label, action.as_ref(), cx))
            .on_click(move |_, window, cx| {
                workspace
                    .update(cx, |workspace, cx| {
                        if is_popped_out {
                            workspace.dock_panel_by_id(panel_id, window, cx);
                        } else {
                            workspace.pop_out_panel_by_id(panel_id, window, cx);
                        }
                    })
                    .log_err();
            })
            .into_any_element()
    }
}

const SAVE_BOUNDS_DEBOUNCE: Duration = Duration::from_millis(200);

#[derive(Default)]
pub(crate) struct Hosting {
    types: HashMap<TypeId, HostableType>,
    pub(crate) popped_out: PoppedOutPanels,
    pub(crate) layout: WindowHosting,
}

/// Where an editor window's panels are, shared by its `MultiWorkspace`, the
/// workspaces in it and its satellites.
pub(crate) type WindowHosting = Rc<RefCell<Layout>>;

#[derive(Default)]
pub(crate) struct Layout {
    editor_window: Option<AnyWindowHandle>,
    surfaces: Vec<Surface>,
    /// Set once the user docks a panel here, which leaves no surface behind.
    docked_here: bool,
}

/// A popped out panel of an editor window, identified by its panel key.
struct Surface {
    key: SharedString,
    visible: bool,
    bounds: Option<WindowBounds>,
    display: Option<Uuid>,
    focus_on_open: bool,
    state: SatelliteState,
}

enum SatelliteState {
    Hidden,
    Opening,
    Shown(Satellite),
}

struct Satellite {
    window: WindowHandle<SatelliteWindow>,
    modal_layer: Entity<ModalLayer>,
    toast_layer: Entity<ToastLayer>,
}

impl Layout {
    pub(crate) fn new(editor_window: AnyWindowHandle) -> Self {
        Self {
            editor_window: Some(editor_window),
            ..Self::default()
        }
    }

    pub(crate) fn serialized(&self) -> Vec<SerializedSatellite> {
        self.surfaces
            .iter()
            .map(|surface| SerializedSatellite {
                panels: vec![surface.key.to_string()],
                visible: surface.visible,
                bounds: surface.bounds.map(Into::into),
                display: surface.display,
            })
            .collect()
    }

    /// Whether the window keeps its own placement, whatever project it shows.
    pub(crate) fn has_own_placement(&self) -> bool {
        self.docked_here || !self.surfaces.is_empty()
    }

    /// Replaces the placement with a saved one. Returns the satellites that no
    /// longer belong, for the caller to close.
    #[must_use]
    pub(crate) fn restore(
        &mut self,
        satellites: &[SerializedSatellite],
    ) -> Vec<WindowHandle<SatelliteWindow>> {
        let mut previous = std::mem::take(&mut self.surfaces);
        let mut stale = Vec::new();
        for satellite in satellites {
            for key in &satellite.panels {
                if self.surface(key).is_some() {
                    continue;
                }
                let mut surface = match previous.iter().position(|surface| surface.key == *key) {
                    Some(index) => previous.swap_remove(index),
                    None => Surface {
                        key: key.clone().into(),
                        visible: false,
                        bounds: None,
                        display: None,
                        focus_on_open: false,
                        state: SatelliteState::Hidden,
                    },
                };
                surface.visible = satellite.visible;
                match &surface.state {
                    SatelliteState::Shown(shown) if !surface.visible => {
                        stale.push(shown.window);
                        surface.state = SatelliteState::Hidden;
                    }
                    SatelliteState::Shown(_) => {}
                    SatelliteState::Hidden | SatelliteState::Opening => {
                        surface.bounds = satellite.bounds.clone().map(Into::into);
                        surface.display = satellite.display;
                    }
                }
                self.surfaces.push(surface);
            }
        }
        stale.extend(
            previous
                .into_iter()
                .filter_map(|surface| match surface.state {
                    SatelliteState::Shown(satellite) => Some(satellite.window),
                    SatelliteState::Hidden | SatelliteState::Opening => None,
                }),
        );
        stale
    }

    fn surface(&self, key: &str) -> Option<&Surface> {
        self.surfaces.iter().find(|surface| surface.key == key)
    }

    fn surface_mut(&mut self, key: &str) -> Option<&mut Surface> {
        self.surfaces.iter_mut().find(|surface| surface.key == key)
    }

    fn satellite_for(&self, window: AnyWindowHandle) -> Option<&Satellite> {
        self.surfaces
            .iter()
            .find_map(|surface| match &surface.state {
                SatelliteState::Shown(satellite)
                    if satellite.window.window_id() == window.window_id() =>
                {
                    Some(satellite)
                }
                _ => None,
            })
    }
}

/// How a project's panels were last placed, for windows that open it later.
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct ProjectPlacement {
    pub(crate) satellites: Vec<SerializedSatellite>,
    /// Panels the user docked. Showing the project in a window that has them
    /// popped out does not undo that.
    docked: BTreeSet<String>,
}

impl ProjectPlacement {
    /// Records what a window showed for the project. Panels that the window does
    /// not have popped out are not forgotten: only docking them does that.
    pub(crate) fn show(&mut self, satellites: Vec<SerializedSatellite>) {
        for satellite in satellites {
            if satellite.panels.iter().any(|key| self.docked.contains(key)) {
                continue;
            }
            self.forget(&satellite.panels);
            self.satellites.push(satellite);
        }
    }

    fn forget(&mut self, keys: &[String]) {
        self.satellites
            .retain(|satellite| !satellite.panels.iter().any(|key| keys.contains(key)));
    }

    /// Records that the user docked the panel, or popped it out again.
    pub(crate) fn set_docked(&mut self, key: &str, docked: bool) {
        if docked {
            self.forget(&[key.to_string()]);
            self.docked.insert(key.to_string());
        } else {
            self.docked.remove(key);
        }
    }
}

const PROJECT_PLACEMENT_NAMESPACE: &str = "project_satellites";

/// Records by project, as last written. Reading the database alone could miss a
/// write that is still queued.
#[derive(Default)]
struct ProjectPlacements(HashMap<String, String>);

impl Global for ProjectPlacements {}

fn stored_project_placement(project: &str, cx: &App) -> Option<String> {
    cx.try_global::<ProjectPlacements>()
        .and_then(|placements| placements.0.get(project).cloned())
        .or_else(|| {
            KeyValueStore::global(cx)
                .scoped(PROJECT_PLACEMENT_NAMESPACE)
                .read(project)
                .log_err()
                .flatten()
        })
}

pub(crate) fn project_placement(project: &str, cx: &App) -> ProjectPlacement {
    stored_project_placement(project, cx)
        .and_then(|json| serde_json::from_str(&json).log_err())
        .unwrap_or_default()
}

pub(crate) fn update_project_placement(
    project: String,
    cx: &mut App,
    update: impl FnOnce(&mut ProjectPlacement),
) -> Task<()> {
    let stored = stored_project_placement(&project, cx);
    let mut placement = project_placement(&project, cx);
    update(&mut placement);
    let Some(json) = serde_json::to_string(&placement).log_err() else {
        return Task::ready(());
    };
    if stored.as_ref() == Some(&json) {
        return Task::ready(());
    }
    cx.default_global::<ProjectPlacements>()
        .0
        .insert(project.clone(), json.clone());
    let kvp = KeyValueStore::global(cx);
    cx.background_spawn(async move {
        kvp.scoped(PROJECT_PLACEMENT_NAMESPACE)
            .write(project, json)
            .await
            .log_err();
    })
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
    update_window_maybe_current(editor_window, window, cx, update)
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
    in_editor_window(window, cx, |window, cx| {
        workspace.update(cx, |workspace, cx| update(workspace, window, cx))
    })?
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
            .when(
                !workspace.hosting.layout.borrow().surfaces.is_empty(),
                |div| {
                    div.on_action(cx.listener(|workspace, _: &MovePanelToDock, window, cx| {
                        let keys = workspace
                            .hosting
                            .layout
                            .borrow()
                            .surfaces
                            .iter()
                            .map(|surface| surface.key.clone())
                            .collect::<Vec<_>>();
                        for key in keys {
                            workspace.dock_surface(&key, true, window, cx);
                        }
                    }))
                },
            )
        });
    })
    .detach();
}

// `persistent_name` is a storage key, so it is not always fit for display.
fn window_title(panel: &dyn PanelHandle, window: &Window, cx: &App) -> SharedString {
    panel
        .icon_tooltip(window, cx)
        .unwrap_or_else(|| panel.persistent_name())
        .into()
}

impl Workspace {
    pub fn register_hostable_panel<T: Hostable>(&mut self) {
        self.hosting.types.insert(
            TypeId::of::<T>(),
            HostableType {
                view_lister: Rc::new(|view: &AnyView, cx: &App| {
                    view.clone()
                        .downcast::<T>()
                        .map(|panel| panel.read(cx).view_entities(cx))
                        .unwrap_or_default()
                }),
                has_window_button: T::HAS_WINDOW_BUTTON,
            },
        );
    }

    pub fn is_hostable(&self, panel: &dyn PanelHandle) -> bool {
        self.hostable_type(panel).is_some()
    }

    fn hostable_type(&self, panel: &dyn PanelHandle) -> Option<&HostableType> {
        self.hosting.types.get(&panel.to_any().entity_type())
    }

    fn view_lister(&self, panel: &dyn PanelHandle) -> Option<ViewLister> {
        self.hostable_type(panel)
            .map(|hostable| hostable.view_lister.clone())
    }

    pub(crate) fn is_popped_out(&self, panel_id: EntityId) -> bool {
        self.hosting.popped_out.borrow().contains_key(&panel_id)
    }

    pub(crate) fn popped_out_panels(&self) -> Vec<Arc<dyn PanelHandle>> {
        self.hosting.popped_out.borrow().values().cloned().collect()
    }

    pub(crate) fn popped_out_panel<T: Panel>(&self) -> Option<Arc<dyn PanelHandle>> {
        self.hosting
            .popped_out
            .borrow()
            .values()
            .find(|panel| panel.to_any().downcast::<T>().is_ok())
            .cloned()
    }

    fn popped_out_panel_for_key(&self, key: &str) -> Option<Arc<dyn PanelHandle>> {
        self.hosting
            .popped_out
            .borrow()
            .values()
            .find(|panel| panel.panel_key() == key)
            .cloned()
    }

    fn popped_out_key(&self, panel_id: EntityId) -> Option<&'static str> {
        self.hosting
            .popped_out
            .borrow()
            .get(&panel_id)
            .map(|panel| panel.panel_key())
    }

    /// The window showing the panel's satellite, if it is popped out and visible.
    pub fn satellite_window<T: Panel>(&self) -> Option<AnyWindowHandle> {
        if !self.owns_window_chrome() {
            return None;
        }
        let key = self.popped_out_panel::<T>()?.panel_key();
        match &self.hosting.layout.borrow().surface(key)?.state {
            SatelliteState::Shown(satellite) => Some(satellite.window.into()),
            SatelliteState::Hidden | SatelliteState::Opening => None,
        }
    }

    /// Views watching for what the user can see observe the `MultiWorkspace`,
    /// but those in a satellite do not learn that the editor window was activated.
    pub(crate) fn notify_hosted_panels_of_activation(&mut self, cx: &mut Context<Self>) {
        if self.hosting.popped_out.borrow().is_empty() {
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
        let Some(panel) = self
            .all_docks()
            .into_iter()
            .find_map(|dock| dock.read(cx).panel_for_id(panel_id).cloned())
        else {
            return;
        };
        // Only a `MultiWorkspace` window has somewhere to keep the placement.
        if !self.is_hostable(panel.as_ref())
            || self.hosting.layout.borrow().editor_window != Some(window.window_handle())
        {
            return;
        }

        {
            let mut layout = self.hosting.layout.borrow_mut();
            if layout.surface(panel.panel_key()).is_none() {
                layout.surfaces.push(Surface {
                    key: panel.panel_key().into(),
                    visible: true,
                    bounds: None,
                    display: None,
                    focus_on_open: true,
                    state: SatelliteState::Hidden,
                });
            }
        }
        self.sync_hosted_panels(window, cx);
        self.show_hosted_panel(panel_id, true, window, cx);
        self.record_panel_choice(panel.panel_key(), false, cx);
        self.save_hosting(cx);
        self.serialize_workspace(window, cx);
        cx.notify();
    }

    /// Moves panels in or out of their docks to match the window's placement.
    /// `window` must be the editor window.
    pub(crate) fn sync_hosted_panels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panels = self
            .all_docks()
            .into_iter()
            .flat_map(|dock| {
                dock.read(cx)
                    .panels()
                    .map(|panel| (dock.clone(), panel.clone()))
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        for (dock, panel) in panels {
            let panel_id = panel.panel_id();
            let Some(view_lister) = self.view_lister(panel.as_ref()) else {
                continue;
            };
            let should_pop_out = self
                .hosting
                .layout
                .borrow()
                .surface(panel.panel_key())
                .is_some();
            match (should_pop_out, self.is_popped_out(panel_id)) {
                (true, false) => {
                    let had_focus = panel.panel_focus_handle(cx).contains_focused(window, cx);
                    if panel.is_zoomed(window, cx) {
                        panel.set_zoomed(false, window, cx);
                    }
                    self.hosting.popped_out.borrow_mut().insert(panel_id, panel);
                    dock.update(cx, |dock, cx| dock.release_panel(panel_id, window, cx));
                    if had_focus {
                        self.active_pane().focus_handle(cx).focus(window, cx);
                    }
                }
                (false, true) => {
                    self.hosting.popped_out.borrow_mut().remove(&panel_id);
                    unpin_views(&panel, &view_lister, window.window_handle(), cx);
                }
                (true, true) | (false, false) => {}
            }
        }
    }

    /// Marks a panel that is about to be added to a dock, so that the dock does
    /// not show it if it belongs in a satellite.
    pub(crate) fn hold_back_hosted_panel(&self, panel: Arc<dyn PanelHandle>) {
        if self.is_hostable(panel.as_ref())
            && self
                .hosting
                .layout
                .borrow()
                .surface(panel.panel_key())
                .is_some()
        {
            self.hosting
                .popped_out
                .borrow_mut()
                .insert(panel.panel_id(), panel);
        }
    }

    /// Opens satellites and points them at this workspace's panels, if this
    /// workspace is the one its window displays.
    pub(crate) fn sync_satellites(&mut self, cx: &mut Context<Self>) {
        if !self.owns_window_chrome() {
            return;
        }
        let layout = self.hosting.layout.clone();
        let mut layout = layout.borrow_mut();
        for surface in &mut layout.surfaces {
            let panel = self.popped_out_panel_for_key(&surface.key);
            match &surface.state {
                SatelliteState::Hidden if surface.visible && panel.is_some() => {
                    surface.state = SatelliteState::Opening;
                    let workspace = cx.entity();
                    let key = surface.key.clone();
                    // Opening a window draws it immediately, which reads the workspace.
                    cx.defer(move |cx| open_satellite(workspace, key, cx));
                }
                SatelliteState::Shown(satellite) => {
                    let window = satellite.window;
                    let content = panel.and_then(|panel| self.satellite_content(panel, cx));
                    cx.defer(move |cx| {
                        window
                            .update(cx, |satellite, window, cx| {
                                satellite.set_content(content, window, cx)
                            })
                            .log_err();
                    });
                }
                SatelliteState::Hidden | SatelliteState::Opening => {}
            }
        }
    }

    fn satellite_content(
        &self,
        panel: Arc<dyn PanelHandle>,
        cx: &mut Context<Self>,
    ) -> Option<NewContent> {
        let hostable = self.hostable_type(panel.as_ref())?;
        Some(NewContent {
            view_lister: hostable.view_lister.clone(),
            has_window_button: hostable.has_window_button,
            workspace: cx.entity(),
            panel,
        })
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
        if let Some(key) = self.popped_out_key(panel_id) {
            self.dock_surface(key, true, window, cx);
        }
    }

    /// `by_user` is false when docking is only a fallback, which is not to be
    /// remembered as the user's choice.
    fn dock_surface(
        &mut self,
        key: &str,
        by_user: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor_window) = self.hosting.layout.borrow().editor_window else {
            return;
        };
        if window.window_handle() != editor_window {
            let workspace = cx.weak_entity();
            let key = key.to_string();
            cx.defer(move |cx| {
                editor_window
                    .update(cx, |_, window, cx| {
                        workspace.update(cx, |workspace, cx| {
                            workspace.dock_surface(&key, by_user, window, cx)
                        })
                    })
                    .and_then(|result| result)
                    .log_err();
            });
            return;
        }

        let surface = {
            let mut layout = self.hosting.layout.borrow_mut();
            let Some(index) = layout
                .surfaces
                .iter()
                .position(|surface| surface.key == key)
            else {
                return;
            };
            layout.docked_here |= by_user;
            layout.surfaces.remove(index)
        };
        let panel = self.popped_out_panel_for_key(&surface.key);
        self.sync_hosted_panels(window, cx);
        if let SatelliteState::Shown(satellite) = surface.state {
            satellite
                .window
                .update(cx, |_, window, _| window.remove_window())
                .log_err();
        }

        if let Some(panel) = panel {
            for dock in self.all_docks() {
                dock.update(cx, |dock, cx| {
                    if let Some(index) = dock.panel_index_for_id(panel.panel_id()) {
                        dock.activate_panel(index, window, cx);
                        dock.set_open(true, window, cx);
                    }
                });
            }
            window.activate_window();
            panel.activation_focus_handle(cx).focus(window, cx);
        }
        if by_user {
            self.record_panel_choice(key, true, cx);
        }
        self.save_hosting(cx);
        self.serialize_workspace(window, cx);
        cx.notify();
    }

    /// Opens the panel's satellite if it is hidden, and if `focus` is set brings
    /// it forward. Does nothing for a docked panel, or in a workspace that is not
    /// displayed, whose panels have no satellite to appear in.
    pub(crate) fn show_hosted_panel(
        &mut self,
        panel_id: EntityId,
        focus: bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self.hosting.popped_out.borrow().get(&panel_id).cloned() else {
            return;
        };
        if !self.owns_window_chrome() {
            return;
        }
        let layout = self.hosting.layout.clone();
        let became_visible = {
            let mut layout = layout.borrow_mut();
            let Some(surface) = layout.surface_mut(panel.panel_key()) else {
                return;
            };
            let became_visible = !std::mem::replace(&mut surface.visible, true);
            match &surface.state {
                SatelliteState::Hidden => surface.focus_on_open = focus,
                SatelliteState::Opening => surface.focus_on_open |= focus,
                SatelliteState::Shown(satellite) if focus => {
                    let focus_handle = panel.activation_focus_handle(cx);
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
                SatelliteState::Shown(_) => {}
            }
            became_visible
        };
        self.sync_satellites(cx);
        if became_visible {
            self.save_hosting(cx);
        }
    }

    /// Closes the panel's satellite. The panel stays popped out.
    pub(crate) fn hide_hosted_panel(
        &mut self,
        panel_id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.popped_out_key(panel_id) else {
            return;
        };
        if !self.owns_window_chrome() {
            return;
        }
        let satellite = {
            let mut layout = self.hosting.layout.borrow_mut();
            let Some(surface) = layout.surface_mut(key) else {
                return;
            };
            surface.visible = false;
            std::mem::replace(&mut surface.state, SatelliteState::Hidden)
        };
        if let SatelliteState::Shown(satellite) = satellite {
            update_window_maybe_current(satellite.window.into(), window, cx, |window, _| {
                window.remove_window()
            })
            .log_err();
        }
        self.save_hosting(cx);
    }

    /// Makes this workspace independent of the window it is being removed from,
    /// which keeps its placement for the workspaces that stay.
    pub(crate) fn leave_window(&mut self, cx: &mut Context<Self>) {
        let layout = std::mem::take(&mut self.hosting.layout);
        let editor_window = layout.borrow().editor_window;
        let panels = self.popped_out_panels();
        self.hosting.popped_out.borrow_mut().clear();
        let Some(editor_window) = editor_window else {
            return;
        };
        for panel in panels {
            if let Some(view_lister) = self.view_lister(panel.as_ref()) {
                unpin_views(&panel, &view_lister, editor_window, cx);
            }
        }
    }

    /// Drops all hosting state for a panel that is being removed altogether. The
    /// window's placement is kept, in case the panel comes back.
    pub(crate) fn forget_hosted_panel(
        &mut self,
        panel_id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self.hosting.popped_out.borrow_mut().remove(&panel_id) else {
            return;
        };
        if let Some(view_lister) = self.view_lister(panel.as_ref()) {
            unpin_views(&panel, &view_lister, window.window_handle(), cx);
        }
        if !self.owns_window_chrome() {
            return;
        }
        let satellite = self
            .hosting
            .layout
            .borrow_mut()
            .surface_mut(panel.panel_key())
            .map(|surface| std::mem::replace(&mut surface.state, SatelliteState::Hidden));
        if let Some(SatelliteState::Shown(satellite)) = satellite {
            update_window_maybe_current(satellite.window.into(), window, cx, |window, _| {
                window.remove_window()
            })
            .log_err();
        }
    }

    /// Whether the user is in the panel's satellite, with the panel focused.
    pub(crate) fn is_hosted_panel_focused(
        &self,
        panel_id: EntityId,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let Some(panel) = self.hosting.popped_out.borrow().get(&panel_id).cloned() else {
            return false;
        };
        let satellite = match self
            .hosting
            .layout
            .borrow()
            .surface(panel.panel_key())
            .map(|surface| &surface.state)
        {
            Some(SatelliteState::Shown(satellite)) => satellite.window,
            _ => return false,
        };
        let focus_handle = panel.panel_focus_handle(cx);
        update_window_maybe_current(satellite.into(), window, cx, |window, cx| {
            window.is_window_active() && focus_handle.contains_focused(window, cx)
        })
        .log_err()
        .unwrap_or(false)
    }

    /// Returns focus to the editor after the user toggled away from a satellite.
    pub(crate) fn focus_editor_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editor_window = editor_window_for(window.window_handle(), cx);
        let focus_handle = self.active_pane().focus_handle(cx);
        update_window_maybe_current(editor_window, window, cx, |window, cx| {
            window.activate_window();
            focus_handle.focus(window, cx);
        })
        .log_err();
    }

    /// The modal layer of the satellite `window`, or else the workspace's own.
    pub(crate) fn modal_layer_for(&self, window: &Window) -> Entity<ModalLayer> {
        self.hosting
            .layout
            .borrow()
            .satellite_for(window.window_handle())
            .map_or(&self.modal_layer, |satellite| &satellite.modal_layer)
            .clone()
    }

    /// The toast layer of the satellite the user is in, or else the workspace's own.
    pub(crate) fn active_toast_layer(&self, cx: &App) -> Entity<ToastLayer> {
        let layout = self.hosting.layout.borrow();
        cx.active_window()
            .and_then(|window| layout.satellite_for(window))
            .map_or(&self.toast_layer, |satellite| &satellite.toast_layer)
            .clone()
    }

    /// What the project's placement is saved under: the host and root paths, as
    /// for the workspace itself.
    pub(crate) fn placement_key(&self, cx: &App) -> Option<String> {
        let paths = PathList::new(&self.root_paths(cx));
        let project = self.project().read(cx);
        if paths.is_empty() || project.is_via_collab() {
            return None;
        }
        let host = project
            .remote_connection_options(cx)
            .map(remote::RemoteConnectionIdentity::from);
        Some(format!("{host:?}\n{}", paths.serialize().paths))
    }

    fn record_panel_choice(&self, key: &str, docked: bool, cx: &mut Context<Self>) {
        if let Some(multi_workspace) = self.multi_workspace().cloned() {
            let key = key.to_string();
            cx.defer(move |cx| {
                multi_workspace
                    .update(cx, |multi_workspace, cx| {
                        multi_workspace.record_panel_choice(&key, docked, cx)
                    })
                    .log_err();
            });
        }
    }

    fn save_hosting(&self, cx: &mut Context<Self>) {
        if let Some(multi_workspace) = self.multi_workspace().cloned() {
            cx.defer(move |cx| {
                multi_workspace
                    .update(cx, |multi_workspace, cx| multi_workspace.serialize(cx))
                    .log_err();
            });
        }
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
}

fn view_ids(panel: &Arc<dyn PanelHandle>, view_lister: &ViewLister, cx: &App) -> Vec<EntityId> {
    let mut view_ids = view_lister(&panel.to_any(), cx);
    view_ids.push(panel.panel_id());
    view_ids
}

// Panel entities are pinned as trees, so that what they create follows them.
fn unpin_views(
    panel: &Arc<dyn PanelHandle>,
    view_lister: &ViewLister,
    editor_window: AnyWindowHandle,
    cx: &mut App,
) {
    for entity_id in view_ids(panel, view_lister, cx) {
        cx.unpin_entity_tree(entity_id, editor_window);
    }
}

fn update_window_maybe_current<R>(
    target: AnyWindowHandle,
    window: &mut Window,
    cx: &mut App,
    update: impl FnOnce(&mut Window, &mut App) -> R,
) -> anyhow::Result<R> {
    if target == window.window_handle() {
        Ok(update(window, cx))
    } else {
        target.update(cx, |_, window, cx| update(window, cx))
    }
}

fn open_satellite(workspace: Entity<Workspace>, key: SharedString, cx: &mut App) {
    let layout = workspace.read(cx).hosting.layout.clone();
    let (editor_window, saved_bounds, saved_display, focus) = {
        let layout = layout.borrow();
        let (Some(editor_window), Some(surface)) = (layout.editor_window, layout.surface(&key))
        else {
            return;
        };
        if !matches!(surface.state, SatelliteState::Opening) {
            return;
        }
        (
            editor_window,
            surface.bounds,
            surface.display,
            surface.focus_on_open,
        )
    };

    // The displayed workspace may have changed since this was requested.
    let Some(multi_workspace) = workspace.read(cx).multi_workspace().cloned() else {
        return;
    };
    let Some(workspace) = multi_workspace
        .upgrade()
        .map(|multi_workspace| multi_workspace.read(cx).workspace().clone())
    else {
        return;
    };
    let content = workspace.update(cx, |workspace, cx| {
        workspace
            .popped_out_panel_for_key(&key)
            .and_then(|panel| workspace.satellite_content(panel, cx))
    });
    let Some(content) = content else {
        if let Some(surface) = layout.borrow_mut().surface_mut(&key) {
            surface.state = SatelliteState::Hidden;
        }
        return;
    };

    let panel = content.panel.clone();
    let Ok((viewport_size, default_width, title, editor_display)) =
        editor_window.update(cx, |_, window, cx| {
            (
                window.viewport_size(),
                panel.default_size(window, cx),
                window_title(panel.as_ref(), window, cx),
                window.display(cx),
            )
        })
    else {
        return;
    };
    let connected_display = saved_display.and_then(|uuid| {
        cx.displays()
            .into_iter()
            .find(|display| display.uuid().ok() == Some(uuid))
    });
    let is_saved_display_gone = saved_display.is_some() && connected_display.is_none();
    let display = connected_display.or_else(|| editor_display.clone());
    let display_id = display.as_ref().map(|display| display.id());
    let window_bounds = match saved_bounds {
        Some(bounds) if !is_saved_display_gone => bounds,
        Some(bounds) => WindowBounds::centered(display_id, bounds.get_bounds().size, cx),
        None => WindowBounds::centered(
            display_id,
            size(default_width.max(px(480.)), viewport_size.height),
            cx,
        ),
    };

    let window_bounds = fit_to_displays(window_bounds, display.clone(), editor_display, cx);

    let build_window_options = workspace.read(cx).app_state().build_window_options;
    let mut options = build_window_options(display.and_then(|display| display.uuid().ok()), cx);
    options.window_bounds = Some(window_bounds);
    options.window_min_size = Some(size(px(300.), px(240.)));
    options.kind = WindowKind::Normal;
    options.focus = focus;
    options.show = true;
    options.owner = Some(editor_window);
    options.tabbing_identifier = None;
    if let Some(titlebar) = options.titlebar.as_mut() {
        titlebar.title = Some(title);
    }

    let open_window = cx.open_window(options, {
        let layout = layout.clone();
        let key = key.clone();
        move |window, cx| {
            let satellite = cx.new(|cx| {
                SatelliteWindow::new(layout.clone(), key, editor_window, focus, window, cx)
            });
            satellite.update(cx, |satellite, cx| {
                satellite.set_content(Some(content), window, cx)
            });
            window.on_unhandled_action(move |action, _, cx| {
                if forward_to_editor(editor_window, action, cx) {
                    cx.stop_propagation();
                }
            });
            window.on_unhandled_action_availability(move |action, _, cx| {
                can_forward_to_editor(editor_window, action, cx)
            });
            if focus {
                window.activate_window();
            }
            satellite
        }
    });

    cx.spawn(async move |cx| {
        let window = open_window.await;
        cx.update(|cx| satellite_opened(&layout, &key, multi_workspace, window, cx));
    })
    .detach();
}

/// Keeps a window that is about to open within reach on the displays that are
/// connected now.
fn fit_to_displays(
    window_bounds: WindowBounds,
    display: Option<Rc<dyn PlatformDisplay>>,
    editor_display: Option<Rc<dyn PlatformDisplay>>,
    cx: &App,
) -> WindowBounds {
    let fit = |bounds: Bounds<Pixels>| {
        // Bounds are relative to the window's own display on macOS.
        if cfg!(target_os = "macos") {
            let monitors = display
                .as_ref()
                .map(|display| display.monitor_bounds())
                .unwrap_or_default();
            return fit_to_monitors(bounds, &monitors);
        }
        // Otherwise only X11 lets a window choose its position. Elsewhere, at
        // most the size is ours to correct.
        if cx.compositor_name() == "X11" {
            let monitors = cx
                .displays()
                .iter()
                .flat_map(|display| display.monitor_bounds())
                .collect::<Vec<_>>();
            fit_to_monitors(bounds, &monitors)
        } else {
            match editor_display.clone().or_else(|| cx.primary_display()) {
                Some(display) => {
                    Bounds::new(bounds.origin, bounds.size.min(&display.bounds().size))
                }
                None => bounds,
            }
        }
    };
    match window_bounds {
        WindowBounds::Windowed(bounds) => WindowBounds::Windowed(fit(bounds)),
        WindowBounds::Maximized(bounds) => WindowBounds::Maximized(fit(bounds)),
        WindowBounds::Fullscreen(bounds) => WindowBounds::Fullscreen(fit(bounds)),
    }
}

/// Shrinks `window` to the monitor it mostly lies on, and moves it onto that
/// monitor unless enough of it is already visible on some monitor.
fn fit_to_monitors(window: Bounds<Pixels>, monitors: &[Bounds<Pixels>]) -> Bounds<Pixels> {
    // 100px of the window, plus the client-side shadow that its bounds include.
    const MIN_VISIBLE: Pixels = px(110.);

    let overlap_area = |monitor: &Bounds<Pixels>| {
        let overlap = window.intersect(monitor).size;
        f32::from(overlap.width).max(0.) * f32::from(overlap.height).max(0.)
    };
    // `max_by` keeps the last of equal elements, and the first monitor is the
    // one to fall back to.
    let Some(target) = monitors
        .iter()
        .rev()
        .max_by(|a, b| overlap_area(a).total_cmp(&overlap_area(b)))
    else {
        return window;
    };

    let size = window.size.min(&target.size);
    let fitted = Bounds::new(window.origin, size);
    let is_reachable = monitors.iter().any(|monitor| {
        let overlap = fitted.intersect(monitor).size;
        overlap.width >= MIN_VISIBLE.min(size.width)
            && overlap.height >= MIN_VISIBLE.min(size.height)
    });
    if is_reachable {
        return fitted;
    }

    let furthest = target.origin
        + point(
            target.size.width - size.width,
            target.size.height - size.height,
        );
    Bounds::new(window.origin.max(&target.origin).min(&furthest), size)
}

fn satellite_opened(
    layout: &WindowHosting,
    key: &str,
    multi_workspace: WeakEntity<MultiWorkspace>,
    window: anyhow::Result<WindowHandle<SatelliteWindow>>,
    cx: &mut App,
) {
    let satellite = window.and_then(|window| {
        let view = window.entity(cx)?;
        Ok((window, view))
    });
    let editor_window = layout.borrow().editor_window;
    let Some(editor_window) = editor_window else {
        return;
    };
    match satellite {
        Ok((window, view)) => {
            let view = view.read(cx);
            let satellite = Satellite {
                window,
                modal_layer: view.modal_layer.clone(),
                toast_layer: view.toast_layer.clone(),
            };
            let shown = match layout.borrow_mut().surface_mut(key) {
                Some(surface) if matches!(surface.state, SatelliteState::Opening) => {
                    surface.state = SatelliteState::Shown(satellite);
                    // Reopening it later must not take focus unprompted.
                    surface.focus_on_open = false;
                    true
                }
                _ => false,
            };
            if shown {
                // The displayed workspace may have changed while it opened.
                multi_workspace
                    .update(cx, |multi_workspace, cx| {
                        let workspace = multi_workspace.workspace().clone();
                        workspace.update(cx, |workspace, cx| workspace.sync_satellites(cx));
                    })
                    .log_err();
            } else {
                // Hidden or docked while the window was opening.
                window
                    .update(cx, |_, window, _| window.remove_window())
                    .log_err();
            }
        }
        Err(error) => {
            log::error!("failed to open a panel window: {error:#}");
            // Docked is the fallback when a panel cannot be hosted.
            editor_window
                .update(cx, |_, window, cx| {
                    multi_workspace.update(cx, |multi_workspace, cx| {
                        let workspace = multi_workspace.workspace().clone();
                        workspace.update(cx, |workspace, cx| {
                            workspace.dock_surface(key, false, window, cx)
                        });
                    })
                })
                .and_then(|result| result)
                .log_err();
        }
    }
}

/// Runs an action the satellite could not handle in the editor window, and
/// brings that window forward. Returns false if the editor window cannot
/// handle it either.
fn forward_to_editor(editor_window: AnyWindowHandle, action: &dyn Action, cx: &mut App) -> bool {
    if !can_forward_to_editor(editor_window, action, cx) {
        return false;
    }
    let action = action.boxed_clone();
    editor_window
        .update(cx, |_, window, cx| {
            // Activation has to be requested before the action runs, so that
            // whatever it opens or brings forward (a settings window, a
            // satellite) ends up in front of the editor window.
            window.activate_window();
            window.dispatch_action(action, cx);
        })
        .is_ok()
}

/// Whether [`forward_to_editor`] would run the action.
fn can_forward_to_editor(
    editor_window: AnyWindowHandle,
    action: &dyn Action,
    cx: &mut App,
) -> bool {
    // Navigation and text editing only ever make sense where the user is.
    let name = action.name();
    if name.starts_with("menu::") || name.starts_with("editor::") {
        return false;
    }
    editor_window
        .update(cx, |_, window, cx| window.is_action_available(action, cx))
        .unwrap_or(false)
}

/// The panel a satellite is about to show.
struct NewContent {
    workspace: Entity<Workspace>,
    panel: Arc<dyn PanelHandle>,
    view_lister: ViewLister,
    has_window_button: bool,
}

struct Content {
    workspace: WeakEntity<Workspace>,
    panel: Arc<dyn PanelHandle>,
    view_lister: ViewLister,
    pinned: HashSet<EntityId>,
    has_window_button: bool,
    _observation: Subscription,
}

/// The root view of a window that hosts a panel outside its editor window.
pub struct SatelliteWindow {
    layout: WindowHosting,
    key: SharedString,
    editor_window: AnyWindowHandle,
    content: Option<Content>,
    /// Kept while waiting for the displayed workspace to load its panel.
    title: SharedString,
    title_bar: Option<SatelliteTitleBar>,
    modal_layer: Entity<ModalLayer>,
    toast_layer: Entity<ToastLayer>,
    focus_handle: FocusHandle,
    save_bounds: Task<()>,
    _subscriptions: [Subscription; 2],
}

impl SatelliteWindow {
    fn new(
        layout: WindowHosting,
        key: SharedString,
        editor_window: AnyWindowHandle,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let window_id = window.window_handle().window_id();
        cx.default_global::<SatelliteOwners>()
            .0
            .insert(window_id, editor_window);
        cx.on_release(move |this, cx| this.released(window_id, cx))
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
            cx.observe_window_bounds(window, |this, window, cx| this.bounds_changed(window, cx)),
        ];

        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            this.update(cx, |this, cx| this.closed_by_user(cx))
                .log_err();
            true
        });

        let focus_handle = cx.focus_handle();
        if focus {
            focus_handle.focus(window, cx);
        }
        let title_bar = cx
            .try_global::<SatelliteTitleBarBuilder>()
            .map(|builder| builder.0)
            .map(|build| build(cx));
        let this = Self {
            title_bar,
            layout,
            key,
            editor_window,
            content: None,
            title: SharedString::default(),
            modal_layer: cx.new(|_| ModalLayer::new()),
            toast_layer: cx.new(|_| ToastLayer::new()),
            focus_handle,
            save_bounds: Task::ready(()),
            _subscriptions: subscriptions,
        };
        this.record_bounds(window, cx);
        this
    }

    fn set_content(
        &mut self,
        content: Option<NewContent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self
            .content
            .as_ref()
            .map(|content| content.panel.panel_id());
        if current == content.as_ref().map(|content| content.panel.panel_id()) {
            return;
        }
        if let Some(previous) = self.content.take() {
            unpin_views(
                &previous.panel,
                &previous.view_lister,
                self.editor_window,
                cx,
            );
        }
        if let Some(content) = content {
            let panel = content.panel.clone();
            self.title = window_title(panel.as_ref(), window, cx);
            self.content = Some(Content {
                _observation: cx.observe(&content.workspace, |_, _, cx| cx.notify()),
                workspace: content.workspace.downgrade(),
                panel: content.panel,
                view_lister: content.view_lister,
                pinned: HashSet::default(),
                has_window_button: content.has_window_button,
            });
            self.pin_new_views(window, cx);
            panel.set_active(true, window, cx);
            panel.activation_focus_handle(cx).focus(window, cx);
        } else {
            self.focus_handle.focus(window, cx);
        }
        cx.notify();
    }

    fn pin_new_views(&mut self, window: &Window, cx: &mut App) {
        let Some(content) = &mut self.content else {
            return;
        };
        for entity_id in view_ids(&content.panel, &content.view_lister, cx) {
            if content.pinned.insert(entity_id) {
                cx.pin_entity_tree(entity_id, window.window_handle());
            }
        }
    }

    /// Returns whether the bounds differ from the ones already recorded.
    fn record_bounds(&self, window: &Window, cx: &App) -> bool {
        let bounds = window.window_bounds();
        let display = window.display(cx).and_then(|display| display.uuid().ok());
        // Without a screen, macOS reports placeholder bounds.
        if cfg!(target_os = "macos") && display.is_none() {
            return false;
        }
        let mut layout = self.layout.borrow_mut();
        let Some(surface) = layout.surface_mut(&self.key) else {
            return false;
        };
        let changed = surface.bounds != Some(bounds) || surface.display != display;
        surface.bounds = Some(bounds);
        surface.display = display;
        changed
    }

    fn bounds_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.record_bounds(window, cx) {
            return;
        }
        let editor_window = self.editor_window;
        self.save_bounds = cx.spawn(async move |_, cx| {
            cx.background_executor().timer(SAVE_BOUNDS_DEBOUNCE).await;
            cx.update(|cx| save_placement(editor_window, cx));
        });
    }

    /// Closing the satellite closes the panel. It stays popped out.
    fn closed_by_user(&mut self, cx: &mut Context<Self>) {
        if let Some(surface) = self.layout.borrow_mut().surface_mut(&self.key) {
            surface.visible = false;
            surface.state = SatelliteState::Hidden;
        }
        let editor_window = self.editor_window;
        cx.defer(move |cx| save_placement(editor_window, cx));
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.closed_by_user(cx);
        window.remove_window();
    }

    fn released(&mut self, window_id: WindowId, cx: &mut App) {
        cx.default_global::<SatelliteOwners>().0.remove(&window_id);
        let still_hidden = {
            let mut layout = self.layout.borrow_mut();
            match layout.surface_mut(&self.key) {
                Some(surface) => {
                    if let SatelliteState::Shown(satellite) = &surface.state
                        && satellite.window.window_id() == window_id
                    {
                        surface.state = SatelliteState::Hidden;
                    }
                    matches!(surface.state, SatelliteState::Hidden)
                }
                // Docked, where the panel is already in use again.
                None => false,
            }
        };
        let Some(content) = self.content.take() else {
            return;
        };
        let editor_window = self.editor_window;
        unpin_views(&content.panel, &content.view_lister, editor_window, cx);
        if still_hidden {
            cx.defer(move |cx| {
                // The editor window is gone when the satellite closed along with it.
                editor_window
                    .update(cx, |_, window, cx| {
                        content.panel.set_active(false, window, cx)
                    })
                    .ok();
            });
        }
    }

    fn move_to_dock(&mut self, _: &MovePanelToDock, _: &mut Window, cx: &mut Context<Self>) {
        let editor_window = self.editor_window;
        let key = self.key.clone();
        cx.defer(move |cx| {
            editor_window
                .update(cx, |root, window, cx| {
                    let Ok(multi_workspace) = root.downcast::<MultiWorkspace>() else {
                        return;
                    };
                    let workspace = multi_workspace.read(cx).workspace().clone();
                    workspace.update(cx, |workspace, cx| {
                        workspace.dock_surface(&key, true, window, cx)
                    });
                })
                .log_err();
        });
    }
}

fn save_placement(editor_window: AnyWindowHandle, cx: &mut App) {
    if let Some(window) = editor_window.downcast::<MultiWorkspace>() {
        // The editor window is gone if it is closing along with the satellite,
        // having saved its placement already.
        window
            .update(cx, |multi_workspace, _, cx| multi_workspace.serialize(cx))
            .ok();
    }
}

impl Render for SatelliteWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.pin_new_views(window, cx);

        let ui_font = theme_settings::setup_ui_font(window, cx);
        let key_context = self
            .content
            .as_ref()
            .and_then(|content| content.workspace.upgrade())
            .map(|workspace| workspace.read(cx).key_context(cx))
            .unwrap_or_default();
        let decorations = window.window_decorations();
        let show_dock_button = self
            .content
            .as_ref()
            .is_none_or(|content| !content.has_window_button);
        let header_children = vec![
            div()
                .pl_1()
                .child(Label::new(self.title.clone()).size(LabelSize::Small))
                .into_any_element(),
            h_flex()
                .px_1()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(show_dock_button, |this| {
                    this.child(
                        IconButton::new("move-panel-to-dock", IconName::ThisWindow)
                            .icon_size(IconSize::Small)
                            .tooltip(Tooltip::text("Move Back to Dock"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.move_to_dock(&MovePanelToDock, window, cx)
                            })),
                    )
                })
                .into_any_element(),
        ];
        let header = self
            .title_bar
            .as_ref()
            .map(|title_bar| title_bar(header_children, cx));
        let colors = cx.theme().colors();

        client_side_decorations(
            v_flex()
                .relative()
                .size_full()
                .key_context(key_context)
                .track_focus(&self.focus_handle)
                .font(ui_font)
                .text_color(colors.text)
                .bg(colors.panel_background)
                // Children are not clipped to rounded corners, so keep the
                // panel's own square backgrounds clear of the bottom ones.
                .map(|this| match decorations {
                    Decorations::Server => this,
                    Decorations::Client { tiling } => this
                        .rounded_client_corners(tiling)
                        .when(!tiling.bottom, |this| {
                            this.pb(CLIENT_SIDE_DECORATION_ROUNDING * 0.6)
                        }),
                })
                .on_action(cx.listener(Self::move_to_dock))
                .on_action(cx.listener(|this, _: &CloseWindow, window, cx| this.close(window, cx)))
                .on_action(|_: &Minimize, window, _| window.minimize_window())
                .on_action(|_: &Zoom, window, _| window.zoom_window())
                .on_action(|_: &ToggleFullScreen, window, cx| toggle_full_screen(window, cx))
                .on_action(dispatch_action_sequence)
                .children(header)
                .child(
                    div()
                        .key_context("Dock")
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .border_t_1()
                        .border_color(colors.border)
                        .children(self.content.as_ref().map(|content| content.panel.to_any())),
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
    use util::path;

    use super::*;
    use crate::{
        DockPosition, MultiWorkspace,
        dock::test::{TestPanel, ToggleTestPanel},
    };

    actions!(hosting_test, [RecordWindow, ShowDialog]);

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
    async fn test_forwarded_actions_are_available(cx: &mut TestAppContext) {
        let test = Test::new(cx).await;
        let satellite = test.pop_out(cx);
        assert!(test.is_active(satellite, cx));

        cx.update(|cx| {
            assert!(cx.is_action_available(&RecordWindow));
            assert!(!cx.is_action_available(&ShowDialog), "nothing handles it");
            assert!(!cx.is_action_available(&menu::Cancel));
        });
    }

    #[gpui::test]
    async fn test_opening_from_outside_uses_the_editor_window(cx: &mut TestAppContext) {
        let test = Test::new(cx).await;
        let project = Project::test(FakeFs::new(cx.executor()), [], cx).await;
        cx.add_window(|window, cx| MultiWorkspace::test_new(project, window, cx));
        let satellite = test.pop_out(cx);
        assert!(test.is_active(satellite, cx));

        let window = crate::activate_any_workspace_window(&mut cx.to_async());
        cx.run_until_parked();

        assert_eq!(window.map(Into::into), Some(test.editor));
        assert!(test.is_active(satellite, cx));
    }

    #[gpui::test]
    async fn test_windows_shown_by_forwarded_actions_stay_in_front(cx: &mut TestAppContext) {
        let test = Test::new(cx).await;
        let satellite = test.pop_out(cx);
        let dialog = Rc::new(RefCell::new(None::<AnyWindowHandle>));
        test.update(cx, {
            let dialog = dialog.clone();
            move |workspace, _, cx| {
                workspace.register_action(move |_, _: &ShowDialog, _, cx| {
                    // Like the settings window: brought forward right away if it
                    // is open, and otherwise opened once the workspace is free.
                    let existing = *dialog.borrow();
                    if let Some(existing) = existing {
                        existing
                            .update(cx, |_, window, _| window.activate_window())
                            .log_err();
                        return;
                    }
                    let dialog = dialog.clone();
                    cx.defer(move |cx| {
                        let window = cx.open_window(Default::default(), |window, cx| {
                            window.activate_window();
                            cx.new(|_| gpui::Empty)
                        });
                        cx.spawn(async move |_| {
                            *dialog.borrow_mut() = window.await.log_err().map(Into::into);
                        })
                        .detach();
                    });
                });
                cx.notify();
            }
        });

        // Once to open the window, and again with it already open.
        for _ in 0..2 {
            cx.update_window(satellite, |_, window, _| window.activate_window())
                .unwrap();
            cx.run_until_parked();
            test.dispatch(satellite, ShowDialog, cx);
            let dialog = dialog.borrow().expect("the window should have opened");
            assert!(test.is_active(dialog, cx));
        }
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

    impl Test {
        async fn add_workspace(&self, cx: &mut TestAppContext) -> Entity<Workspace> {
            let project = Project::test(FakeFs::new(cx.executor()), [], cx).await;
            let workspace = self
                .editor
                .downcast::<MultiWorkspace>()
                .unwrap()
                .update(cx, |multi_workspace, window, cx| {
                    multi_workspace.retain_active_workspace(cx);
                    multi_workspace.test_add_workspace(project, window, cx)
                })
                .unwrap();
            cx.run_until_parked();
            workspace
        }

        fn add_panel(
            &self,
            workspace: &Entity<Workspace>,
            cx: &mut TestAppContext,
        ) -> Entity<TestPanel> {
            let panel = cx
                .update_window(self.editor, |_, window, cx| {
                    workspace.update(cx, |workspace, cx| {
                        workspace.register_hostable_panel::<TestPanel>();
                        let panel = cx.new(|cx| TestPanel::new(DockPosition::Right, 0, cx));
                        workspace.add_panel(panel.clone(), window, cx);
                        panel
                    })
                })
                .unwrap();
            cx.run_until_parked();
            panel
        }

        fn activate(&self, workspace: &Entity<Workspace>, cx: &mut TestAppContext) {
            self.editor
                .downcast::<MultiWorkspace>()
                .unwrap()
                .update(cx, |multi_workspace, window, cx| {
                    multi_workspace.activate(workspace.clone(), None, window, cx)
                })
                .unwrap();
            cx.run_until_parked();
        }

        fn saved_placement(&self, cx: &mut TestAppContext) -> Vec<SerializedSatellite> {
            self.editor
                .downcast::<MultiWorkspace>()
                .unwrap()
                .read_with(cx, |multi_workspace, _| {
                    multi_workspace.serialized_satellites()
                })
                .unwrap()
        }
    }

    fn pinned_window(
        panel: &Entity<TestPanel>,
        cx: &mut TestAppContext,
    ) -> Option<AnyWindowHandle> {
        cx.update(|cx| cx.pinned_window(panel.entity_id()))
    }

    #[gpui::test]
    async fn test_satellite_follows_the_displayed_workspace(cx: &mut TestAppContext) {
        let test = Test::new(cx).await;
        let satellite = test.pop_out(cx);

        let other = test.add_workspace(cx).await;
        assert_eq!(
            cx.windows().len(),
            2,
            "the satellite stays while panels load"
        );
        assert_eq!(pinned_window(&test.panel, cx), None);

        let other_panel = test.add_panel(&other, cx);
        assert_eq!(cx.windows().len(), 2);
        assert_eq!(pinned_window(&other_panel, cx), Some(satellite));
        cx.read(|cx| {
            let other = other.read(cx);
            assert_eq!(other.satellite_window::<TestPanel>(), Some(satellite));
            assert!(other.right_dock().read(cx).active_panel().is_none());
            assert_eq!(
                test.workspace.read(cx).satellite_window::<TestPanel>(),
                None
            );
            assert!(other_panel.read(cx).active);
        });

        test.activate(&test.workspace, cx);
        assert_eq!(test.satellite(cx), Some(satellite));
        assert_eq!(pinned_window(&test.panel, cx), Some(satellite));
        assert_eq!(pinned_window(&other_panel, cx), None);

        // Docking applies to the window, so to every workspace in it.
        test.dispatch(satellite, MovePanelToDock, cx);
        assert_eq!(cx.windows().len(), 1);
        assert_eq!(pinned_window(&test.panel, cx), None);
        test.activate(&other, cx);
        cx.read(|cx| assert!(!other.read(cx).is_panel_popped_out::<TestPanel>()));
        assert_eq!(cx.windows().len(), 1);
    }

    #[gpui::test]
    async fn test_workspace_leaving_the_window_is_unpinned(cx: &mut TestAppContext) {
        let test = Test::new(cx).await;
        let other = test.add_workspace(cx).await;
        let other_panel = test.add_panel(&other, cx);
        test.activate(&test.workspace, cx);
        let satellite = test.pop_out(cx);
        test.activate(&other, cx);
        assert_eq!(pinned_window(&other_panel, cx), Some(satellite));

        let removed = test
            .editor
            .downcast::<MultiWorkspace>()
            .unwrap()
            .update(cx, |multi_workspace, window, cx| {
                multi_workspace.remove(
                    [other.clone()],
                    crate::multi_workspace::RemovalIntent::CloseProject,
                    window,
                    cx,
                )
            })
            .unwrap()
            .await
            .unwrap();
        assert!(removed);
        cx.run_until_parked();

        assert_eq!(pinned_window(&other_panel, cx), None);
        cx.read(|cx| assert!(!other.read(cx).is_panel_popped_out::<TestPanel>()));
        assert_eq!(cx.windows().len(), 2);
        assert!(!test.saved_placement(cx).is_empty());
    }

    #[gpui::test]
    async fn test_placement_is_restored(cx: &mut TestAppContext) {
        let test = Test::new(cx).await;
        let satellite = test.pop_out(cx);
        cx.simulate_window_resize(satellite, size(px(640.), px(500.)));
        cx.executor().advance_clock(SAVE_BOUNDS_DEBOUNCE);
        cx.run_until_parked();
        let saved = test.saved_placement(cx);
        let saved: Vec<SerializedSatellite> =
            serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();

        // Closing the editor window keeps the placement.
        VisualTestContext::from_window(test.editor, cx).update(|window, _| window.remove_window());
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 0);
        assert!(saved[0].visible);

        for panel_loaded_first in [false, true] {
            let project = Project::test(FakeFs::new(cx.executor()), [], cx).await;
            let window = cx.add_window(|window, cx| MultiWorkspace::test_new(project, window, cx));
            let workspace = window
                .read_with(cx, |multi_workspace, _| multi_workspace.workspace().clone())
                .unwrap();
            let restored = Test {
                workspace: workspace.clone(),
                panel: test.panel.clone(),
                editor: window.into(),
                action_windows: Default::default(),
            };
            let restore = |cx: &mut TestAppContext| {
                window
                    .update(cx, |multi_workspace, window, cx| {
                        multi_workspace.restore_satellites(&saved, window, cx)
                    })
                    .unwrap();
                cx.run_until_parked();
            };
            let panel = if panel_loaded_first {
                let panel = restored.add_panel(&workspace, cx);
                restore(cx);
                panel
            } else {
                restore(cx);
                assert_eq!(cx.windows().len(), 1);
                restored.add_panel(&workspace, cx)
            };

            let satellite = restored.satellite(cx).expect("the satellite should reopen");
            assert_eq!(pinned_window(&panel, cx), Some(satellite));
            cx.update_window(satellite, |_, window, _| {
                assert_eq!(window.viewport_size(), size(px(640.), px(500.)));
            })
            .unwrap();
            cx.update_window(satellite, |_, window, _| window.remove_window())
                .unwrap();
            window
                .update(cx, |_, window, _| window.remove_window())
                .unwrap();
            cx.run_until_parked();
        }
    }

    /// Opens a folder the way recent projects, the CLI and the open dialog do, in
    /// a new window unless one is given.
    async fn open_project(
        path: &str,
        window: Option<AnyWindowHandle>,
        app_state: &Arc<crate::AppState>,
        cx: &mut TestAppContext,
    ) -> Test {
        let window = window.and_then(|window| window.downcast::<MultiWorkspace>());
        let options = crate::OpenOptions {
            requesting_window: window,
            open_mode: if window.is_some() {
                crate::OpenMode::Activate
            } else {
                crate::OpenMode::NewWindow
            },
            ..Default::default()
        };
        let result = cx
            .update(|cx| crate::open_paths(&[path.into()], app_state.clone(), options, cx))
            .await
            .unwrap();
        cx.run_until_parked();
        let mut test = Test {
            workspace: result.workspace.clone(),
            panel: cx.new(|cx| TestPanel::new(DockPosition::Right, 0, cx)),
            editor: result.window.into(),
            action_windows: Default::default(),
        };
        test.panel = test.add_panel(&result.workspace, cx);
        test
    }

    async fn project_app_state(paths: &[&str], cx: &mut TestAppContext) -> Arc<crate::AppState> {
        let app_state = cx.update(|cx| {
            let app_state = crate::AppState::test(cx);
            super::init(cx);
            app_state
        });
        for path in paths {
            app_state
                .fs
                .as_fake()
                .insert_tree(path, serde_json::json!({}))
                .await;
        }
        app_state
    }

    fn close(window: AnyWindowHandle, cx: &mut TestAppContext) {
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }

    fn is_popped_out(test: &Test, cx: &mut TestAppContext) -> bool {
        test.workspace.read_with(cx, |workspace, _| {
            workspace.is_panel_popped_out::<TestPanel>()
        })
    }

    #[gpui::test]
    async fn test_reopened_project_gets_its_placement_back(cx: &mut TestAppContext) {
        let (first, second) = (path!("/reopen/first"), path!("/reopen/second"));
        let app_state = project_app_state(&[first, second], cx).await;
        let other = open_project(second, None, &app_state, cx).await;
        let project = open_project(first, None, &app_state, cx).await;

        let satellite = project.pop_out(cx);
        cx.simulate_window_resize(satellite, size(px(640.), px(500.)));
        cx.executor().advance_clock(SAVE_BOUNDS_DEBOUNCE);
        cx.run_until_parked();
        close(project.editor, cx);
        assert!(!is_popped_out(&other, cx));

        let project = open_project(first, None, &app_state, cx).await;
        let satellite = project.satellite(cx).expect("the satellite should reopen");
        cx.update_window(satellite, |_, window, _| {
            assert_eq!(window.viewport_size(), size(px(640.), px(500.)));
        })
        .unwrap();

        project.dispatch(satellite, CloseWindow, cx);
        close(project.editor, cx);
        let project = open_project(first, None, &app_state, cx).await;
        assert!(is_popped_out(&project, cx));
        assert_eq!(project.satellite(cx), None, "it was not visible");
        close(project.editor, cx);

        // A window with no placement of its own takes the project's.
        let project = open_project(first, Some(other.editor), &app_state, cx).await;
        assert!(is_popped_out(&project, cx));

        project.update(cx, |workspace, window, cx| {
            workspace.dock_panel::<TestPanel>(window, cx)
        });
        close(project.editor, cx);
        let project = open_project(first, None, &app_state, cx).await;
        assert!(!is_popped_out(&project, cx));
        assert_eq!(cx.windows().len(), 1);
    }

    #[gpui::test]
    async fn test_docked_project_stays_docked_after_visiting_other_windows(
        cx: &mut TestAppContext,
    ) {
        let (docked, popped) = (path!("/visit/docked"), path!("/visit/popped"));
        let app_state = project_app_state(&[docked, popped], cx).await;

        let project = open_project(docked, None, &app_state, cx).await;
        project.pop_out(cx);
        project.update(cx, |workspace, window, cx| {
            workspace.dock_panel::<TestPanel>(window, cx)
        });
        close(project.editor, cx);

        let other = open_project(popped, None, &app_state, cx).await;
        other.pop_out(cx);
        let visit = open_project(docked, Some(other.editor), &app_state, cx).await;
        assert!(
            visit.satellite(cx).is_some(),
            "switching projects keeps the satellite showing"
        );
        close(visit.editor, cx);

        let project = open_project(docked, None, &app_state, cx).await;
        assert!(!is_popped_out(&project, cx));
    }

    #[gpui::test]
    async fn test_window_placement_overrides_project_placement(cx: &mut TestAppContext) {
        let path = path!("/precedence/project");
        let app_state = project_app_state(&[path], cx).await;
        let project = open_project(path, None, &app_state, cx).await;
        project.pop_out(cx);
        close(project.editor, cx);

        let project = open_project(path, None, &app_state, cx).await;
        assert_eq!(cx.windows().len(), 2);
        // As session restore does for a window that had nothing popped out.
        project
            .editor
            .downcast::<MultiWorkspace>()
            .unwrap()
            .update(cx, |multi_workspace, window, cx| {
                multi_workspace.restore_satellites(&[], window, cx)
            })
            .unwrap();
        cx.run_until_parked();

        assert!(!is_popped_out(&project, cx));
        assert_eq!(cx.windows().len(), 1);
        assert_eq!(pinned_window(&project.panel, cx), None);
    }

    #[test]
    fn test_fit_to_monitors() {
        let bounds = |x: f32, y: f32, width: f32, height: f32| {
            Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
        };
        let monitors = [bounds(0., 0., 1920., 1080.), bounds(1920., 0., 1280., 800.)];
        let fit = |window| fit_to_monitors(window, &monitors);

        let on_second = bounds(2100., 100., 700., 600.);
        assert_eq!(fit(on_second), on_second);
        let spanning = bounds(1800., 100., 700., 600.);
        assert_eq!(fit(spanning), spanning);
        let barely_visible = bounds(-590., 970., 700., 600.);
        assert_eq!(fit(barely_visible), barely_visible);

        // Too little would be visible.
        assert_eq!(
            fit(bounds(-591., 100., 700., 600.)),
            bounds(0., 100., 700., 600.)
        );
        // In the gap below the shorter monitor.
        assert_eq!(
            fit(bounds(2100., 900., 700., 600.)),
            bounds(1220., 480., 700., 600.)
        );
        // Larger than the monitor it is on.
        assert_eq!(
            fit(bounds(1920., 0., 1600., 1000.)),
            bounds(1920., 0., 1280., 800.)
        );
        // Its monitor is gone.
        assert_eq!(
            fit_to_monitors(on_second, &monitors[..1]),
            bounds(1220., 100., 700., 600.)
        );
        assert_eq!(fit_to_monitors(on_second, &[]), on_second);
    }

    #[gpui::test]
    async fn test_restored_size_is_limited_to_the_display(cx: &mut TestAppContext) {
        let test = Test::new(cx).await;
        let satellite = test.pop_out(cx);
        cx.simulate_window_resize(satellite, size(px(5000.), px(4000.)));
        cx.update_window(satellite, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();

        test.update(cx, |workspace, window, cx| {
            workspace.show_hosted_panel(test.panel.panel_id(), true, window, cx)
        });
        cx.run_until_parked();

        let satellite = test.satellite(cx).expect("the satellite should reopen");
        let display_size = cx.update(|cx| cx.displays()[0].bounds().size);
        cx.update_window(satellite, |_, window, _| {
            assert_eq!(window.viewport_size(), display_size);
        })
        .unwrap();
    }

    #[gpui::test]
    async fn test_window_manager_close_hides_and_is_remembered(cx: &mut TestAppContext) {
        let test = Test::new(cx).await;
        let satellite = test.pop_out(cx);

        assert!(VisualTestContext::from_window(satellite, cx).simulate_close());
        // The platform closes the window once allowed to.
        cx.update_window(satellite, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();

        assert_eq!(cx.windows().len(), 1);
        cx.read(|cx| assert!(!test.panel.read(cx).active));
        let saved = test.saved_placement(cx);
        assert!(!saved[0].visible);

        let project = Project::test(FakeFs::new(cx.executor()), [], cx).await;
        let window = cx.add_window(|window, cx| MultiWorkspace::test_new(project, window, cx));
        window
            .update(cx, |multi_workspace, window, cx| {
                multi_workspace.restore_satellites(&saved, window, cx)
            })
            .unwrap();
        let workspace = window
            .read_with(cx, |multi_workspace, _| multi_workspace.workspace().clone())
            .unwrap();
        let restored = Test {
            workspace: workspace.clone(),
            panel: test.panel.clone(),
            editor: window.into(),
            action_windows: Default::default(),
        };
        restored.add_panel(&workspace, cx);
        assert_eq!(cx.windows().len(), 2, "only the two editor windows");
        cx.read(|cx| {
            let workspace = workspace.read(cx);
            assert!(workspace.is_panel_popped_out::<TestPanel>());
            assert!(workspace.right_dock().read(cx).active_panel().is_none());
        });
    }
}
