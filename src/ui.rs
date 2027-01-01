mod drag_source;
mod drop_target;
mod image;
#[cfg_attr(target_os = "windows", path = "ui/originals_windows.rs")]
mod originals;
mod placement;
mod preferences;
mod preview;
mod removal;
mod rows;
mod scroll;
mod thumbnail;

// Keep the literal MIME spellings in sync on the two sides of a drag.
#[cfg(any(not(target_os = "windows"), test))]
mod plain_text {
    pub(super) const UTF8: &str = "text/plain;charset=utf-8";
    pub(super) const SPACED_UTF8: &str = "text/plain; charset=utf-8";
    pub(super) const PLAIN: &str = "text/plain";
    pub(super) const PLAIN_TEXT_FORMATS: [&str; 3] = [UTF8, SPACED_UTF8, PLAIN];
}

use crate::platform;
use crate::services::{DesktopAction, DesktopServices};
use directories::ProjectDirs;
use drag_source::add_drag_source;
#[cfg(not(target_os = "windows"))]
use drop_target::receive_drop;
use drop_target::{Receipt, attach_drop_target};
use gio::prelude::*;
use glib::types::StaticType;
#[cfg(not(target_os = "windows"))]
use glib::value::ToValue;
use gtk::gdk;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use uuid::Uuid;
use yeet::i18n::{set_language, tr};
use yeet::model::{AddReport, ShelfItem, ShelfModel};
use yeet::settings::{
    MAX_SHELF_OPACITY, MIN_SHELF_OPACITY, SHELF_WIDTH, ScreenEdge, Settings, Theme,
};

thread_local! {
    /// Holds only the shelf background rule, so the configured opacity can be
    /// reapplied without rebuilding the rest of the stylesheet.
    static SHELF_BACKGROUND: gtk::CssProvider = gtk::CssProvider::new();
}

const SHELF_HEIGHT: i32 = 360;
// Keep two rows of controls visible even with small system fonts.
const MIN_LIST_HEIGHT: i32 = 104;

pub struct Ui {
    _hold: gio::ApplicationHoldGuard,
    app: gtk::Application,
    model: Rc<RefCell<ShelfModel>>,
    originals: RefCell<originals::Originals>,
    settings: Rc<RefCell<Settings>>,
    shelf: gtk::ApplicationWindow,
    preview_window: glib::WeakRef<gtk::Window>,
    suppress_row_hints: Cell<bool>,
    list: gtk::ListBox,
    count: gtk::Label,
    footer: gtk::Box,
    move_handle: gtk::WindowHandle,
    drag_all: gtk::Label,
    next_pin: gtk::Button,
    refreshing: Cell<bool>,
    empty: gtk::Label,
    reopen_hint: gtk::Label,
    restore_empty: gtk::Button,
    hide_button: gtk::Button,
    clear_button: gtk::Button,
    undo_button: gtk::Button,
    undo_slot: gtk::Stack,
    removals: RefCell<Vec<removal::Removal>>,
    missing_notice: gtk::Box,
    missing_name: gtk::Label,
    missing_hint: gtk::Label,
    restore_original: gtk::Button,
    pending_hide: Cell<Option<glib::SourceId>>,
    clipboard_button: gtk::Button,
    notice: gtk::Label,
    notice_timer: Cell<Option<glib::SourceId>>,
    height_before_notice: Cell<Option<i32>>,
    preferences_button: gtk::Button,
    revealer: gtk::Revealer,
    edges: RefCell<Vec<gtk::Window>>,
    shelf_shown: Cell<bool>,
    edge_rebuild_scheduled: Cell<bool>,
    watched_monitors: RefCell<Vec<glib::WeakRef<gdk::Monitor>>>,
    selected: RefCell<HashSet<Uuid>>,
    global_hotkey: RefCell<Option<platform::GlobalHotkey>>,
    /// The live summon-on-drag watch, absent when the mode is off or the
    /// session cannot report drags.
    drag_watch: RefCell<Option<platform::DragWatch>>,
    /// Set while the shelf is on screen only because a drag started.
    ///
    /// It is what tells a drag that ended in nothing from a shelf the user
    /// summoned deliberately, so only the former is taken away again.
    summoned_by_drag: Cell<bool>,
    /// Counts the drags the watch has reported, so the put-back scheduled for
    /// one drag can recognise that another has started since.
    drag_generation: Cell<u64>,
    desktop_services: RefCell<Option<DesktopServices>>,
    drag_active: Cell<bool>,
    #[cfg(not(target_os = "windows"))]
    current_drag: glib::WeakRef<gdk::Drag>,
    #[cfg(target_os = "linux")]
    pending_x11_drop: RefCell<Option<drag_source::X11Drop>>,
    shelf_move: Cell<Option<placement::ShelfMove>>,
    /// The layout the live strips were built from; `None` before the first build.
    edge_layout: RefCell<Option<EdgeLayout>>,
}

/// One monitor's contribution to the edge-strip layout.
#[derive(Debug, Eq, PartialEq)]
struct EdgeStrip {
    connector: Option<String>,
    geometry: (i32, i32, i32, i32),
    scale: i32,
}

/// The complete set of inputs that decide what the edge strips look like.
#[derive(Debug, Eq, PartialEq)]
struct EdgeLayout {
    edge: ScreenEdge,
    strip_size: i32,
    strips: Vec<EdgeStrip>,
}

impl Ui {
    pub fn new(app: &gtk::Application) -> Rc<Self> {
        install_css();
        let mut settings = Settings::load();
        set_language(settings.language);
        apply_theme(settings.theme);
        apply_shelf_opacity(settings.shelf_opacity);
        let settings_shelf_position = settings
            .shelf_position
            .filter(|_| platform::supports_manual_placement());
        platform::set_manual_shelf_position(settings_shelf_position.map(|[x, y]| (x, y)));
        // Yeet owns always-available edge drop targets even while its shelf is
        // hidden, so the primary instance must not exit with no mapped shelf.
        let hold = app.hold();

        let shelf = gtk::ApplicationWindow::builder()
            .application(app)
            .title("Yeet")
            .default_width(SHELF_WIDTH)
            .default_height(SHELF_HEIGHT)
            .decorated(false)
            .resizable(true)
            .build();
        shelf.add_css_class("yeet-shelf");
        shelf.set_accessible_role(gtk::AccessibleRole::Dialog);
        placement::follow_text_scale(&shelf);
        platform::configure_shelf(&shelf, settings.edge);

        let outer = gtk::Box::new(gtk::Orientation::Vertical, 8);
        outer.add_css_class("yeet-content");
        outer.set_margin_top(8);
        outer.set_margin_bottom(8);
        outer.set_margin_start(8);
        outer.set_margin_end(8);

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        header.add_css_class("shelf-header");
        // Keep the move grip separate from the stack drag target.
        let grip = gtk::Image::from_icon_name("list-drag-handle-symbolic");
        grip.set_accessible_role(gtk::AccessibleRole::Presentation);
        grip.set_pixel_size(16);
        grip.set_width_request(32);
        grip.set_height_request(32);
        grip.set_halign(gtk::Align::Start);
        let move_handle = gtk::WindowHandle::builder()
            .child(&grip)
            .focusable(true)
            .focus_on_click(false)
            .visible(platform::supports_manual_placement())
            .build();
        move_handle.set_accessible_role(gtk::AccessibleRole::Group);
        move_handle.add_css_class("shelf-grip");
        move_handle.set_cursor_from_name(Some("move"));

        let count = gtk::Label::new(Some("0"));
        // Separate the heading and number explicitly. Automatic wrapping
        // makes GTK 4.14 disagree about toolbar height during the reveal.
        count.set_hexpand(true);
        count.set_xalign(0.0);
        count.set_justify(gtk::Justification::Center);
        count.set_accessible_role(gtk::AccessibleRole::Status);
        let hide = gtk::Button::new();
        hide.add_css_class("flat");
        header.append(&move_handle);
        let drag_all = gtk::Label::new(None);
        drag_all.set_wrap(true);
        drag_all.set_hexpand(true);
        drag_all.add_css_class("stack-handle");
        drag_all.set_halign(gtk::Align::Fill);
        drag_all.set_cursor_from_name(Some("grab"));
        header.append(&drag_all);
        let next_pin = gtk::Button::new();
        next_pin.add_css_class("flat");
        next_pin.set_visible(false);
        header.append(&next_pin);
        outer.append(&header);

        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::Multiple);
        // In single-click activation mode GtkListBox adds each activated
        // row to the selection, even without Ctrl.
        list.set_activate_on_single_click(false);
        install_row_focus(&list);
        list.set_focusable(true);
        list.set_accessible_role(gtk::AccessibleRole::ListBox);
        list.update_property(&[
            gtk::accessible::Property::MultiSelectable(true),
            gtk::accessible::Property::Orientation(gtk::Orientation::Vertical),
        ]);
        list.add_css_class("boxed-list");
        let empty = gtk::Label::new(None);
        empty.set_wrap(true);
        empty.set_max_width_chars(24);
        empty.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        empty.set_justify(gtk::Justification::Center);
        // Keep a stable button. Replacing a label's link while GTK handles
        // that link's release can destroy its active event controller.
        let placeholder = gtk::Box::new(gtk::Orientation::Vertical, 12);
        placeholder.add_css_class("shelf-hint");
        placeholder.set_margin_top(8);
        placeholder.set_margin_bottom(8);
        placeholder.set_valign(gtk::Align::Center);
        placeholder.append(&empty);
        let restore_empty = gtk::Button::with_label(tr("restore_items"));
        restore_empty.set_halign(gtk::Align::Center);
        restore_empty.set_visible(false);
        if let Some(label) = restore_empty.child().and_downcast::<gtk::Label>() {
            label.set_wrap(true);
            label.set_justify(gtk::Justification::Center);
        }
        placeholder.append(&restore_empty);
        let reopen_hint = gtk::Label::new(None);
        reopen_hint.set_wrap(true);
        reopen_hint.set_max_width_chars(24);
        reopen_hint.set_justify(gtk::Justification::Center);
        placeholder.append(&reopen_hint);
        list.set_placeholder(Some(&placeholder));
        // GtkListBox already scrolls to its cursor. Scrolling the viewport
        // too can take us back to the top when the list itself gets focus
        // after a drop or before a rebuilt row has coordinates.
        let viewport = gtk::Viewport::builder()
            .scroll_to_focus(false)
            .child(&list)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(MIN_LIST_HEIGHT)
            .vexpand(true)
            .child(&viewport)
            .build();
        scroll::install(&list, &scroll.vadjustment());
        // With large text, reserve room for two wrapped names as well
        // as the temporary shelf notice. The row height follows the font.
        scroll.add_css_class("shelf-items");
        outer.append(&scroll);

        let missing_notice = gtk::Box::new(gtk::Orientation::Vertical, 0);
        missing_notice.set_accessible_role(gtk::AccessibleRole::Status);
        missing_notice.set_visible(false);
        missing_notice.add_css_class("shelf-footer");
        missing_notice.add_css_class("shelf-hint");
        let missing_name = gtk::Label::new(None);
        missing_name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        missing_name.set_max_width_chars(24);
        missing_name.set_single_line_mode(true);
        missing_name.set_xalign(0.0);
        missing_notice.append(&missing_name);
        let missing_hint = gtk::Label::new(None);
        missing_hint.set_xalign(0.0);
        missing_hint.set_wrap(true);
        missing_hint.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        missing_hint.set_max_width_chars(24);
        missing_notice.append(&missing_hint);
        let restore_original = gtk::Button::new();
        missing_notice.append(&restore_original);
        outer.append(&missing_notice);

        let notice = gtk::Label::new(None);
        notice.set_accessible_role(gtk::AccessibleRole::Status);
        notice.set_wrap(true);
        notice.set_max_width_chars(24);
        notice.set_justify(gtk::Justification::Center);
        notice.add_css_class("shelf-footer");
        notice.add_css_class("shelf-hint");
        notice.set_visible(false);
        outer.append(&notice);

        let footer = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        footer.add_css_class("shelf-footer");
        footer.set_accessible_role(gtk::AccessibleRole::Toolbar);
        let clear = gtk::Button::new();
        clear.add_css_class("flat");
        let clipboard = gtk::Button::from_icon_name("edit-paste-symbolic");
        clipboard.add_css_class("flat");
        let preferences = gtk::Button::from_icon_name("emblem-system-symbolic");
        preferences.add_css_class("flat");
        let undo = gtk::Button::new();
        undo.add_css_class("flat");
        // Keep the row controls still when Undo appears. At large text
        // sizes a second click on Remove could otherwise land on Pin.
        let undo_slot = gtk::Stack::new();
        undo_slot.add_named(&gtk::Box::default(), Some("empty"));
        undo_slot.add_named(&undo, Some("undo"));
        footer.append(&count);
        footer.append(&undo_slot);
        footer.append(&hide);
        footer.append(&clipboard);
        footer.append(&preferences);
        footer.append(&clear);
        for button in [&undo, &hide, &clipboard, &preferences, &clear] {
            button.add_css_class("touch-target");
        }
        outer.append(&footer);
        let revealer = gtk::Revealer::builder()
            .child(&outer)
            .reveal_child(false)
            .transition_type(placement::transition(settings.edge))
            .transition_duration(if settings.reduced_motion { 0 } else { 180 })
            .build();
        revealer.connect_child_revealed_notify(|revealer| {
            // Once the slide ends the controls can size themselves again.
            revealer.set_width_request(-1);
        });
        shelf.set_child(Some(&revealer));

        let state_path = ProjectDirs::from("io", "hjosugi", "Yeet")
            .map(|dirs| dirs.data_local_dir().join("shelf.json"))
            .unwrap_or_else(|| std::env::temp_dir().join("yeet/shelf.json"));
        let model = if settings.restore_shelf {
            ShelfModel::load_with_deduplication(state_path.clone(), settings.deduplicate_items)
                .unwrap_or_else(|error| {
                    eprintln!("yeet: could not restore shelf: {error}");
                    // Never replace an unreadable shelf on the next edit.
                    settings.restore_shelf = false;
                    ShelfModel::temporary(state_path)
                })
        } else {
            ShelfModel::temporary(state_path)
        };
        let ui = Rc::new(Self {
            _hold: hold,
            app: app.clone(),
            model: Rc::new(RefCell::new(model)),
            originals: RefCell::default(),
            settings: Rc::new(RefCell::new(settings)),
            shelf,
            preview_window: glib::WeakRef::new(),
            suppress_row_hints: Cell::new(false),
            list,
            count,
            footer,
            move_handle,
            drag_all,
            next_pin,
            refreshing: Cell::new(false),
            empty: empty.clone(),
            reopen_hint,
            restore_empty: restore_empty.clone(),
            hide_button: hide.clone(),
            clear_button: clear.clone(),
            undo_button: undo.clone(),
            undo_slot,
            removals: RefCell::default(),
            missing_notice,
            missing_name,
            missing_hint,
            restore_original: restore_original.clone(),
            pending_hide: Cell::new(None),
            clipboard_button: clipboard.clone(),
            notice,
            notice_timer: Cell::new(None),
            height_before_notice: Cell::new(None),
            preferences_button: preferences.clone(),
            revealer,
            edges: RefCell::new(Vec::new()),
            shelf_shown: Cell::new(false),
            edge_rebuild_scheduled: Cell::new(false),
            watched_monitors: RefCell::new(Vec::new()),
            selected: RefCell::new(HashSet::new()),
            global_hotkey: RefCell::new(None),
            drag_watch: RefCell::new(None),
            summoned_by_drag: Cell::new(false),
            drag_generation: Cell::new(0),
            desktop_services: RefCell::new(None),
            drag_active: Cell::new(false),
            #[cfg(not(target_os = "windows"))]
            current_drag: glib::WeakRef::new(),
            #[cfg(target_os = "linux")]
            pending_x11_drop: RefCell::new(None),
            shelf_move: Cell::new(None),
            edge_layout: RefCell::new(None),
        });

        #[cfg(target_os = "linux")]
        drag_source::watch_x11_drops(&ui);
        ui.apply_language();
        ui.track_shelf_focus();
        {
            let ui = ui.clone();
            hide.connect_clicked(move |_| ui.hide());
        }
        for button in [undo, restore_empty, restore_original] {
            let ui = ui.clone();
            button.connect_clicked(move |_| ui.restore_last());
        }
        {
            let ui = ui.clone();
            app.connect_shutdown(move |_| {
                ui.finish_shelf_move();
                ui.discard_removals();
                // `Ui` is in reference cycles, so dropping it never removes the
                // notification-area icon.
                #[cfg(target_os = "windows")]
                ui.desktop_services.borrow_mut().take();
            });
        }
        {
            let ui = ui.clone();
            clear.connect_clicked(move |_| {
                ui.clear_unpinned();
            });
        }
        {
            let ui = ui.clone();
            clipboard.connect_clicked(move |_| ui.capture_clipboard());
        }
        {
            let ui = ui.clone();
            preferences.connect_clicked(move |_| ui.show_settings());
        }
        {
            let shelf = ui.shelf.clone();
            let ui = ui.clone();
            shelf.connect_close_request(move |_| {
                ui.hide();
                glib::Propagation::Stop
            });
        }
        {
            let ui = ui.clone();
            let list = ui.list.clone();
            list.connect_selected_rows_changed(move |_| {
                if !ui.refreshing.get() {
                    // A previous drag or copy notice describes that selection.
                    ui.reset_notice();
                    ui.sync_selection();
                }
            });
        }
        add_drag_source(&ui.drag_all, &ui, None);
        {
            let weak = Rc::downgrade(&ui);
            ui.next_pin.connect_clicked(move |_| {
                if let Some(ui) = weak.upgrade() {
                    let index =
                        next_pinned_index(ui.model.borrow().items(), ui.first_selected_index());
                    if let Some(index) = index {
                        ui.focus_row(index, false);
                    }
                }
            });
        }
        ui.track_shelf_moves();
        install_keyboard(&ui);
        #[cfg(target_os = "windows")]
        platform::keep_dialogs_above(ui.shelf.upcast_ref());

        attach_drop_target(&ui.shelf, &ui, false, None);
        if platform::uses_premapped_shelf() {
            ui.shelf.set_size_request(SHELF_WIDTH, -1);
            ui.shelf.add_css_class("shelf-dormant");
            ui.revealer.set_opacity(0.0);
            {
                let weak = Rc::downgrade(&ui);
                ui.shelf.connect_map(move |shelf| {
                    if let Some(ui) = weak.upgrade() {
                        platform::set_shelf_input_enabled(shelf, ui.shelf_shown.get());
                    }
                });
            }
            // Keep the layer surface mapped before a drag reaches an edge.
            // Its empty input region lets normal pointer and DnD events pass
            // through to applications below until `show()` enables it.
            ui.shelf.set_visible(true);
        }
        ui.refresh();
        ui.rebuild_edges(app);
        if let Some(display) = gdk::Display::default() {
            let monitors = display.monitors();
            let ui_for_change = ui.clone();
            let app = app.clone();
            monitors.connect_items_changed(move |_, _, _, _| {
                ui_for_change.schedule_edge_rebuild(&app);
            });
        }
        {
            let weak = Rc::downgrade(&ui);
            let last_press = Rc::new(Cell::new(None::<Instant>));
            let shortcut = ui.settings.borrow().global_hotkey.clone();
            let hotkey = platform::install_global_hotkey(&shortcut, move || {
                if let Some(ui) = weak.upgrade() {
                    let now = Instant::now();
                    let is_double = last_press
                        .get()
                        .is_some_and(|last| now.duration_since(last) <= Duration::from_millis(500));
                    last_press.set(Some(now));
                    if is_double {
                        ui.capture_clipboard();
                    } else {
                        ui.toggle();
                    }
                }
            });
            *ui.global_hotkey.borrow_mut() = Some(hotkey);
            ui.update_hotkey_accessibility();
        }
        {
            let weak = Rc::downgrade(&ui);
            let services = DesktopServices::install(move |action| {
                let Some(ui) = weak.upgrade() else {
                    return;
                };
                match action {
                    DesktopAction::Toggle => ui.toggle(),
                    DesktopAction::Clear => ui.clear_unpinned(),
                    DesktopAction::Settings => ui.show_settings(),
                    DesktopAction::CaptureClipboard => ui.capture_clipboard(),
                    DesktopAction::Quit => ui.app.quit(),
                }
            });
            services.update_count(ui.model.borrow().items().len());
            *ui.desktop_services.borrow_mut() = Some(services);
        }
        ui.keep_shelf_on_input();
        ui.apply_drag_watch();
        ui
    }

    // If the user starts working on the shelf between the end of an
    // external drag and its delayed dismissal, leave it in their hands.
    fn keep_shelf_on_input(self: &Rc<Self>) {
        let input = gtk::EventControllerLegacy::new();
        input.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        input.connect_event(move |_, event| {
            use gdk::EventType;
            if matches!(
                event.event_type(),
                EventType::ButtonPress
                    | EventType::TouchBegin
                    | EventType::KeyPress
                    | EventType::Scroll
            ) && let Some(ui) = weak.upgrade()
            {
                ui.summoned_by_drag.set(false);
            }
            glib::Propagation::Proceed
        });
        self.shelf.add_controller(input);
    }

    /// Match the live global-drag watch to the setting.
    ///
    /// Turning the mode off releases the watch outright rather than leaving it
    /// installed and ignoring it: on Windows it is a system-wide event hook,
    /// and a user who switched the mode off should stop paying for it.
    fn apply_drag_watch(self: &Rc<Self>) {
        let wanted = self.settings.borrow().summon_on_drag && platform::supports_drag_watch();
        if wanted == self.drag_watch.borrow().is_some() {
            return;
        }
        if !wanted {
            self.drag_watch.borrow_mut().take();
            self.summoned_by_drag.set(false);
            return;
        }
        let weak = Rc::downgrade(self);
        let watch = platform::watch_global_drags(move |phase| {
            if let Some(ui) = weak.upgrade() {
                ui.handle_global_drag(phase);
            }
        });
        *self.drag_watch.borrow_mut() = watch;
    }

    /// Reveal the shelf for the duration of somebody else's drag.
    ///
    /// A shelf that is already up is left exactly as it is: re-showing it
    /// would move the focus mid-drag, and a shelf the user summoned on purpose
    /// must not be taken away when the drag ends. A shelf that is up because
    /// of an earlier drag is instead adopted by this one, which is what keeps
    /// two drags in quick succession from putting it away under the second.
    fn handle_global_drag(self: &Rc<Self>, phase: platform::DragPhase) {
        match phase {
            platform::DragPhase::Begin => {
                self.drag_generation
                    .set(self.drag_generation.get().wrapping_add(1));
                if self.shelf_shown.get() || self.drag_active.get() {
                    return;
                }
                self.summoned_by_drag.set(true);
                // Yoink reveals the shelf on the monitor the drag is happening
                // on, not on whichever monitor the shelf was last placed.
                let monitor = platform::monitor_at_pointer();
                self.show(monitor.as_ref());
            }
            platform::DragPhase::End => {
                if !self.summoned_by_drag.get() {
                    return;
                }
                // The drop that fills the shelf and the release of the mouse
                // button are the same gesture, and they do not arrive in a
                // fixed order: the pointer is watched on another thread while
                // the drop crosses GTK's own event queue. Deciding a moment
                // later costs nothing and stops a successful drop from being
                // followed by the shelf disappearing.
                //
                // The generation is what makes the wait safe. A drag that
                // starts inside it has already claimed the shelf, so this
                // put-back — belonging to the drag before it — stands down.
                let generation = self.drag_generation.get();
                let weak = Rc::downgrade(self);
                glib::timeout_add_local_once(Duration::from_millis(250), move || {
                    let Some(ui) = weak.upgrade() else {
                        return;
                    };
                    if ui.drag_generation.get() != generation || !ui.summoned_by_drag.replace(false)
                    {
                        return;
                    }
                    // Old pins and notes say nothing about this drag.
                    // A successful drop claims the shelf in show_and_keep.
                    if ui.shelf_shown.get() && !ui.drag_active.get() {
                        ui.hide();
                    }
                });
            }
        }
    }

    pub fn handle_arguments(
        self: &Rc<Self>,
        arguments: &[PathBuf],
        toggle: bool,
        clear: bool,
        hidden: bool,
    ) {
        if clear {
            if let Err(error) = self.detach(|item| !item.pinned) {
                return self.report_write_error("remove_failed", error);
            }
            self.selected.borrow_mut().clear();
        }
        let deduplicate_items = self.settings.borrow().deduplicate_items;
        let result = self
            .model
            .borrow_mut()
            .add_paths_report_with_deduplication(arguments.iter().cloned(), deduplicate_items);
        let added = match result {
            Ok(report) => {
                self.select_report(&report);
                report.added > 0
            }
            Err(error) => return self.report_write_error("add_failed", error),
        };
        self.refresh();
        if toggle {
            self.toggle();
        } else if added || (!hidden && !self.model.borrow().items().is_empty()) {
            self.show_and_keep(None);
        } else {
            self.hide_if_empty();
        }
    }

    /// Recreate the edge strips, but only when they would actually differ.
    ///
    /// Rebuilding closes and recreates a window on every monitor, and the
    /// callers ask for one far more often than the answer changes: a monitor
    /// emits `geometry` and `scale-factor` notifications for changes that do
    /// not move it, and the disabled-outputs entry fires on every keystroke.
    /// Recreating regardless makes the strips blink, costs a full window
    /// setup each time, and on a desktop that derives its work area from
    /// these very windows it can feed straight back into itself. Comparing
    /// the layout first makes all of that harmless.
    fn rebuild_edges(self: &Rc<Self>, app: &gtk::Application) {
        let monitors = self.strip_monitors(app);
        let layout = self.edge_layout(&monitors);
        if self.edge_layout.borrow().as_ref() == Some(&layout) {
            return;
        }
        // Taken out of the cell before closing anything: closing a window runs
        // GTK signal handlers, and a rebuild reaching this list again while it
        // is still borrowed would panic.
        let live: Vec<gtk::Window> = self.edges.borrow_mut().drain(..).collect();
        for window in live {
            window.close();
        }
        let mut edges = self.edges.borrow_mut();
        for monitor in monitors {
            let edge = gtk::Window::builder()
                .application(app)
                .title("Yeet edge")
                .decorated(false)
                .default_width(6)
                .focusable(false)
                .build();
            edge.add_css_class("yeet-edge");
            let strip_size = self.settings.borrow().strip_size;
            platform::configure_edge(&edge, &monitor, strip_size, self.settings.borrow().edge);
            // Once the mouse is free, a click should reopen the same shelf
            // without requiring another drag or a registered global shortcut.
            let click = gtk::GestureClick::new();
            click.set_button(gdk::BUTTON_PRIMARY);
            let weak = Rc::downgrade(self);
            let screen = monitor.clone();
            click.connect_released(move |_, presses, _, _| {
                if presses == 1
                    && let Some(ui) = weak.upgrade()
                    && !ui.drag_active.get()
                {
                    ui.present_shelf(Some(&screen));
                }
            });
            edge.add_controller(click);
            attach_drop_target(&edge, self, true, Some(monitor));
            edge.set_visible(true);
            edges.push(edge);
        }
        drop(edges);
        *self.edge_layout.borrow_mut() = Some(layout);
        self.update_edge_hints();
    }

    /// The monitors that should carry a strip, watched for changes on the way.
    ///
    /// Every monitor is watched, including the ones the user turned off: a
    /// disabled output still has to be noticed when it is enabled again.
    fn strip_monitors(self: &Rc<Self>, app: &gtk::Application) -> Vec<gdk::Monitor> {
        if !platform::uses_edge_strips() {
            return Vec::new();
        }
        let Some(display) = gdk::Display::default() else {
            return Vec::new();
        };
        let monitors = display.monitors();
        let mut wanted = Vec::new();
        for index in 0..monitors.n_items() {
            let Some(monitor) = monitors
                .item(index)
                .and_then(|item| item.downcast::<gdk::Monitor>().ok())
            else {
                continue;
            };
            self.watch_monitor(&monitor, app);
            let disabled = platform::output_name(&monitor).is_some_and(|name| {
                self.settings
                    .borrow()
                    .disabled_outputs
                    .iter()
                    .any(|disabled| disabled.eq_ignore_ascii_case(&name))
            });
            if !disabled {
                wanted.push(monitor);
            }
        }
        wanted
    }

    /// Everything the strips are built from, and nothing else.
    fn edge_layout(&self, monitors: &[gdk::Monitor]) -> EdgeLayout {
        let settings = self.settings.borrow();
        EdgeLayout {
            edge: settings.edge,
            strip_size: settings.strip_size,
            strips: monitors
                .iter()
                .map(|monitor| {
                    let geometry = monitor.geometry();
                    EdgeStrip {
                        connector: platform::output_name(monitor),
                        geometry: (
                            geometry.x(),
                            geometry.y(),
                            geometry.width(),
                            geometry.height(),
                        ),
                        scale: monitor.scale_factor(),
                    }
                })
                .collect(),
        }
    }

    fn watch_monitor(self: &Rc<Self>, monitor: &gdk::Monitor, app: &gtk::Application) {
        let mut watched = self.watched_monitors.borrow_mut();
        watched.retain(|weak| weak.upgrade().is_some());
        if watched
            .iter()
            .any(|weak| weak.upgrade().is_some_and(|known| known == *monitor))
        {
            return;
        }

        {
            let weak = Rc::downgrade(self);
            let app = app.clone();
            monitor.connect_scale_factor_notify(move |_| {
                if let Some(ui) = weak.upgrade() {
                    ui.schedule_edge_rebuild(&app);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            let app = app.clone();
            monitor.connect_geometry_notify(move |_| {
                if let Some(ui) = weak.upgrade() {
                    ui.schedule_edge_rebuild(&app);
                }
            });
        }
        watched.push(monitor.downgrade());
    }

    fn schedule_edge_rebuild(self: &Rc<Self>, app: &gtk::Application) {
        if self.edge_rebuild_scheduled.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        let app = app.clone();
        glib::idle_add_local_once(move || {
            if let Some(ui) = weak.upgrade() {
                ui.edge_rebuild_scheduled.set(false);
                ui.rebuild_edges(&app);
            }
        });
    }

    fn sync_selection(&self) {
        // Setting the count tooltip can synchronously query the hovered
        // row's tooltip, which reads the selection to describe pinned drags.
        // Finish updating the IDs before calling back into GTK.
        let rows = self.list.selected_rows();
        let (count, total, mixed) = {
            let model = self.model.borrow();
            let mut selected = self.selected.borrow_mut();
            selected.clear();
            let items: Vec<_> = rows
                .iter()
                .filter_map(|row| model.items().get(row.index() as usize))
                .collect();
            selected.extend(items.iter().map(|item| item.id));
            (
                selected.len(),
                model.items().len(),
                drag_source::mixed_files(&items),
            )
        };
        let mut description = if count == 0 {
            yeet::i18n::shelf_count(total)
        } else {
            tr("selection_count")
                .replace("{selected}", &count.to_string())
                .replace("{total}", &total.to_string())
        };
        if mixed {
            description.push('\n');
            description.push_str(tr("mixed_files"));
        }
        self.count.set_tooltip_text(Some(&description));
        self.count
            .update_property(&[gtk::accessible::Property::Label(&description)]);
        let (key, number) = if count == 0 {
            ("shelf_total", total)
        } else {
            ("shelf_selected", count)
        };
        self.count
            .set_text(&tr(key).replace("{count}", &number.to_string()));
        update_selection_accessibility(&self.list);
    }

    fn refresh(self: &Rc<Self>) {
        self.refresh_at(None);
    }

    fn refresh_at(self: &Rc<Self>, position: Option<scroll::Position>) {
        self.rebuild_rows();
        if self.shelf_shown.get() && !position.is_some_and(|pos| pos.restore(&self.list)) {
            self.focus_selection();
        }
    }

    fn update_shelf_actions(&self, items: &[ShelfItem]) {
        let removable = items.iter().filter(|item| !item.pinned).count();
        // Reserve the longer heading even when the selection is empty.
        // Ctrl+A must not shift the controls at large text sizes.
        self.count
            .set_width_chars((items.len().max(1).ilog10() as i32 + 3).max(6));
        self.clear_button.set_sensitive(removable > 0);
        // The selection count can be identical to the number of unpinned
        // items even when the two sets differ. Name the scope on the button.
        let clear_text = tr("clear_unpinned_count").replace("{count}", &removable.to_string());
        self.clear_button.set_label(&clear_text);
        if let Some(label) = self.clear_button.child().and_downcast::<gtk::Label>() {
            label.set_justify(gtk::Justification::Center);
        }
        let clear_label = format!("{} ({removable})", tr("clear_unpinned"));
        self.clear_button
            .set_tooltip_text((removable > 0).then_some(clear_label.as_str()));
        set_button_accessibility(&self.clear_button, &clear_label, "");
        // When there is no stack to drag, the grip is the only control
        // in the header. Let the whole visible strip move the shelf.
        self.move_handle.set_hexpand(items.len() <= 1);
        self.drag_all.set_visible(items.len() > 1);
        // Keep the pin shortcut in the same place as the shelf grows or
        // shrinks. A short list can still contain several similar versions.
        self.next_pin
            .set_visible(items.len() > 1 && removable < items.len());
        self.drag_all
            .set_text(&format!("{} ({})", tr("drag_all"), items.len()));
        let hint = drag_source::drag_hint(items.iter());
        self.drag_all.set_tooltip_text(Some(&hint));
        self.drag_all
            .update_property(&[gtk::accessible::Property::Description(&hint)]);
        if let Some(services) = self.desktop_services.borrow().as_ref() {
            services.update_count(items.len());
        }
    }

    fn rebuild_rows(self: &Rc<Self>) {
        self.reset_notice();
        self.update_recovery();
        // Ignore partial selections while replacing the list. Row indices
        // refer to the old model until the rebuild is complete.
        self.refreshing.set(true);
        let selected_snapshot = self.selected.borrow().clone();
        // Remove only the rows, not the placeholder widget `set_placeholder`
        // installed: iterating every child would delete it on the first
        // refresh and leave the empty shelf blank.
        let mut child = self.list.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            if widget.is::<gtk::ListBoxRow>() {
                self.list.remove(&widget);
            }
        }
        let model = self.model.borrow();
        let items = model.items();
        self.originals.borrow_mut().sync(self, items);
        self.update_shelf_actions(items);
        for (index, (item, title)) in items.iter().zip(rows::display_titles(items)).enumerate() {
            let row = self.item_row(item, title, index, items.len());
            self.list.append(&row);
            if selected_snapshot.contains(&item.id) {
                self.list.select_row(Some(&row));
            }
        }
        drop(model);
        self.refreshing.set(false);
        self.sync_selection();

        // A stationary pointer may still target the old list when the next
        // Remove or the empty shelf's Undo appears under it. Let GDK deliver
        // its pending motion after layout, before the next button press.
        if self.shelf.is_mapped() {
            self.shelf.add_tick_callback(|_, clock| {
                clock.request_phase(gdk::FrameClockPhase::FLUSH_EVENTS);
                glib::ControlFlow::Break
            });
        }
    }

    fn focus_selection(&self) {
        if let Some(index) = self.first_selected_index() {
            self.focus_row_without_selection(index);
        } else {
            self.focus_row(0, false);
        }
    }

    // An explicit click or shortcut should direct Ctrl+Z to the shelf.
    // A drag hovering over the edge must leave the other app in control.
    fn present_shelf(self: &Rc<Self>, monitor: Option<&gdk::Monitor>) {
        self.close_preview();
        self.show_and_keep(monitor);
        self.shelf.present();
    }

    // Explicit requests and accepted drops (even duplicates) outlast
    // the drag. Merely hovering over an edge does not claim the shelf.
    fn show_and_keep(self: &Rc<Self>, monitor: Option<&gdk::Monitor>) {
        self.summoned_by_drag.set(false);
        self.show(monitor);
    }

    fn show(self: &Rc<Self>, monitor: Option<&gdk::Monitor>) {
        self.cancel_pending_hide();
        self.update_recovery();
        if let Some(monitor) = monitor {
            platform::set_shelf_monitor(&self.shelf, monitor, self.settings.borrow().edge);
        } else if !self.shelf_shown.get() {
            // Only a new reveal returns to the saved position. Dropping on
            // the open shelf provides no monitor, but subsequent resizes
            // must still follow the edge where the user opened it.
            platform::set_reveal_monitor(None);
        }
        self.shelf_shown.set(true);
        if platform::uses_premapped_shelf() {
            self.shelf.remove_css_class("shelf-dormant");
            self.revealer.set_opacity(1.0);
            platform::set_shelf_input_enabled(&self.shelf, true);
        }
        // A sliding revealer reports a fraction of its child's width.
        // Reserve the full minimum before mapping, or a large toolbar
        // can outgrow the allocation during the very next frame.
        if !self.revealer.reveals_child()
            && let Some(content) = self.revealer.child()
        {
            let (minimum, ..) = content.measure(gtk::Orientation::Horizontal, -1);
            self.revealer.set_width_request(minimum);
        }
        self.shelf.set_visible(true);
        self.revealer.set_reveal_child(true);
        self.focus_selection();
    }

    fn hide(self: &Rc<Self>) {
        self.close_preview();
        self.cancel_pending_hide();
        self.reset_notice();
        self.shelf_shown.set(false);
        self.summoned_by_drag.set(false);
        self.finish_shelf_move();
        if self.settings.borrow().reduced_motion {
            finish_shelf_hide(&self.shelf);
            return;
        }
        self.revealer.set_reveal_child(false);
        let shelf = self.shelf.clone();
        let revealer = self.revealer.clone();
        glib::timeout_add_local_once(Duration::from_millis(190), move || {
            if !revealer.reveals_child() {
                finish_shelf_hide(&shelf);
            }
        });
    }

    fn toggle(self: &Rc<Self>) {
        if self.shelf_shown.get() {
            self.hide();
        } else {
            self.present_shelf(None);
        }
    }

    fn hide_if_empty(self: &Rc<Self>) {
        if self.settings.borrow().auto_hide
            && self.model.borrow().items().is_empty()
            && !self.drag_active.get()
        {
            self.hide();
        }
    }

    // A folder may not support change notifications, or a user may start
    // dragging before a pending file event is delivered.
    fn available_items<'a>(&self, mut items: Vec<&'a ShelfItem>) -> Vec<&'a ShelfItem> {
        let first = items.first().copied();
        items.retain(|item| item.is_available());
        if items.is_empty()
            && let Some(item) = first
        {
            self.report_missing(&item.path);
        }
        items
    }

    fn copy_selected(self: &Rc<Self>) {
        self.reset_notice();
        let Some(display) = gdk::Display::default() else {
            return;
        };
        let mut ids = self.selected.borrow().clone();
        if ids.is_empty()
            && let Some(id) = self.focused_id()
        {
            ids.insert(id);
        }
        let model = self.model.borrow();
        let items: Vec<_> = model
            .items()
            .iter()
            .filter(|item| ids.contains(&item.id))
            .collect();
        let items = self.available_items(items);
        if items.is_empty() {
            return;
        }
        let result = drag_source::copy_items(&items, &display.clipboard());
        drop(model);
        self.show_notice(result.unwrap_or_else(|| tr("copy_failed")));
    }

    fn first_selected_index(&self) -> Option<usize> {
        self.list
            .selected_rows()
            .into_iter()
            .map(|row| row.index() as usize)
            .min()
    }

    fn focused_row(&self) -> Option<gtk::ListBoxRow> {
        // GTK includes the widget itself when finding an ancestor.
        gtk::prelude::GtkWindowExt::focus(&self.shelf)?
            .ancestor(gtk::ListBoxRow::static_type())
            .and_downcast()
    }

    fn focused_row_index(&self) -> Option<usize> {
        usize::try_from(self.focused_row()?.index()).ok()
    }

    fn focused_id(&self) -> Option<Uuid> {
        self.focused_row_index()
            .and_then(|index| self.model.borrow().items().get(index).map(|item| item.id))
    }

    /// The current index of an item, or `None` once it has left the shelf.
    fn item_index(&self, id: Uuid) -> Option<usize> {
        self.model
            .borrow()
            .items()
            .iter()
            .position(|item| item.id == id)
    }

    fn report_missing(&self, path: &Path) {
        show_message(&self.shelf, tr("missing_file"), &path.to_string_lossy());
    }

    fn reveal_path(self: &Rc<Self>, path: &Path) {
        if !path.exists() {
            if let Some(parent) = path.parent() {
                open_path(parent);
            }
            return;
        }
        // Opening just the directory can leave a different revision selected.
        #[cfg(target_os = "windows")]
        match platform::reveal_path(path) {
            Ok(()) => self.hide(),
            Err(error) => eprintln!("yeet: reveal failed: {error}"),
        }
        #[cfg(not(target_os = "windows"))]
        {
            let file = gio::File::for_path(path);
            let parent = path.parent().map(Path::to_owned);
            let weak = Rc::downgrade(self);
            gtk::FileLauncher::new(Some(&file)).open_containing_folder(
                Some(&self.shelf),
                gio::Cancellable::NONE,
                move |result| match result {
                    // The always-on-top shelf can obscure the selected file.
                    Ok(()) => {
                        if let Some(ui) = weak.upgrade() {
                            ui.hide();
                        }
                    }
                    Err(error)
                        if error.matches(gtk::DialogError::Dismissed)
                            || error.matches(gtk::DialogError::Cancelled) => {}
                    // Some desktops have no portal or FileManager1 service.
                    Err(_) => {
                        if let Some(parent) = parent {
                            open_path(&parent);
                        }
                    }
                },
            );
        }
    }

    fn focus_row(&self, index: usize, extend_selection: bool) {
        let Some(row) = self.list.row_at_index(index as i32) else {
            if self.restore_original.is_visible() {
                self.restore_original.grab_focus();
            } else if self.restore_empty.is_visible() {
                self.restore_empty.grab_focus();
            } else if self.undo_button.is_child_visible() {
                self.undo_button.grab_focus();
            } else {
                self.list.grab_focus();
            }
            return;
        };
        if !extend_selection {
            self.list.unselect_all();
        }
        self.list.select_row(Some(&row));
        self.focus_list_row(&row);
    }

    fn focus_row_without_selection(&self, index: usize) {
        if let Some(row) = self.list.row_at_index(index as i32) {
            self.focus_list_row(&row);
        } else {
            self.list.grab_focus();
        }
    }

    fn focus_list_row(&self, row: &gtk::ListBoxRow) {
        row.grab_focus();
        // Newly rebuilt rows can receive focus before they have coordinates.
        // Scroll after allocation so a pin or duplicate at the bottom of a
        // long shelf never leaves keyboard focus on an invisible row.
        if row.height() > 0 {
            return;
        }
        let Some(adjustment) = self.list.adjustment() else {
            return;
        };
        // Files can still own the keyboard after a drop. The shelf's
        // focus row must scroll into view even in an inactive window.
        scroll::reveal_after_layout(row, adjustment, |row, _| row.is_focus());
    }

    fn navigate_items(&self, navigation: Navigation, extend_selection: bool) {
        let item_count = self.model.borrow().items().len();
        let current = self
            .focused_row_index()
            .or_else(|| self.first_selected_index());
        if let Some(index) = navigation_target(current, item_count, navigation) {
            self.focus_row(index, extend_selection);
        }
    }

    fn preview_selected(self: &Rc<Self>) {
        if let Some(index) = self
            .focused_row_index()
            .or_else(|| self.first_selected_index())
        {
            self.preview_item(index);
        }
    }

    fn flash_duplicates(&self, ids: &[Uuid]) {
        self.shelf.add_css_class("duplicate");
        let shelf = self.shelf.clone();
        let rows: Vec<gtk::ListBoxRow> = ids
            .iter()
            .filter_map(|id| self.item_index(*id))
            .filter_map(|index| self.list.row_at_index(index as i32))
            .collect();
        for row in &rows {
            row.add_css_class("duplicate");
        }
        if let Some(id) = ids.first()
            && let Some(index) = self.item_index(*id)
        {
            self.focus_row_without_selection(index);
        }
        glib::timeout_add_local_once(Duration::from_millis(450), move || {
            shelf.remove_css_class("duplicate");
            for row in rows {
                row.remove_css_class("duplicate");
            }
        });
    }

    fn select_report(&self, report: &AddReport) {
        if report.added == 0 && report.duplicate_ids.is_empty() {
            return;
        }
        self.forget_readded(&report.added_ids);
        let mut selected = self.selected.borrow_mut();
        selected.clear();
        if self.settings.borrow().stack_multi_drop {
            selected.extend(
                report
                    .added_ids
                    .iter()
                    .chain(&report.duplicate_ids)
                    .copied(),
            );
        } else if let Some(id) = report.duplicate_ids.first().or(report.added_ids.last()) {
            selected.insert(*id);
        }
    }

    fn present_drop_report(self: &Rc<Self>, report: AddReport, monitor: Option<&gdk::Monitor>) {
        if report.rejected > 0 {
            eprintln!(
                "yeet: ignored {} unsupported or unavailable dropped URI(s)",
                report.rejected
            );
        }
        if report.added == 0 && report.duplicate_ids.is_empty() {
            return;
        }
        self.select_report(&report);
        self.refresh();
        self.show_and_keep(monitor);
        if !report.duplicate_ids.is_empty() {
            self.flash_duplicates(&report.duplicate_ids);
            if report.added == 0 {
                self.show_notice(tr("already_here"));
            }
        }
    }

    fn update_edge_hints(&self) {
        let mut hints = Vec::new();
        if platform::manual_shelf_position().is_some() {
            hints.push(tr("reopen_saved"));
        }
        let available = !self.edges.borrow().is_empty();
        self.reopen_hint
            .set_visible(available && !self.restore_empty.get_visible());
        if available {
            let (drag, reopen) = match self.settings.borrow().edge {
                ScreenEdge::Left => ("drag_left", "reopen_left"),
                ScreenEdge::Right => ("drag_right", "reopen_right"),
            };
            self.reopen_hint.set_text(tr(reopen));
            hints.push(tr(drag));
        }
        let description = hints.join("\n");
        self.hide_button
            .update_property(&[gtk::accessible::Property::Description(&description)]);
        hints.insert(0, tr("hide_shelf"));
        self.hide_button.set_tooltip_text(Some(&hints.join("\n")));
    }

    fn apply_language(&self) {
        self.footer
            .update_property(&[gtk::accessible::Property::Label(tr("shelf_actions"))]);
        self.move_handle.update_property(&[
            gtk::accessible::Property::Label(tr("move_shelf")),
            gtk::accessible::Property::Description(tr("move_shelf_hint")),
            gtk::accessible::Property::KeyShortcuts("Left Right Up Down"),
        ]);
        self.move_handle.set_tooltip_text(Some(&format!(
            "{}\n{}",
            tr("move_shelf"),
            tr("move_shelf_hint")
        )));
        self.next_pin.set_label(tr("next_pin"));
        set_button_accessibility(&self.next_pin, tr("next_pin_hint"), "");
        self.shelf.update_property(&[
            gtk::accessible::Property::Label(tr("shelf_title")),
            gtk::accessible::Property::Description(tr("shelf_description")),
        ]);
        self.list.update_property(&[
            gtk::accessible::Property::Label(tr("shelf_items")),
            gtk::accessible::Property::Description(tr("shelf_items_help")),
        ]);
        self.restore_empty.set_label(tr("restore_items"));
        self.restore_original.set_label(tr("ready_to_restore"));
        self.empty.set_text(tr("drop_here"));
        self.empty
            .update_property(&[gtk::accessible::Property::Label(tr("empty_help"))]);
        self.hide_button.set_label(tr("hide"));
        self.update_edge_hints();
        self.clipboard_button
            .set_tooltip_text(Some(&format!("{} (Ctrl+V)", tr("capture_clipboard"))));
        self.preferences_button
            .set_tooltip_text(Some(tr("settings")));
        set_button_accessibility(&self.hide_button, tr("hide_shelf"), "Escape");
        self.update_hotkey_accessibility();
        set_button_accessibility(&self.preferences_button, tr("settings"), "");
    }

    fn update_hotkey_accessibility(&self) {
        let button = &self.clipboard_button;
        set_button_accessibility(button, tr("capture_clipboard"), "Ctrl+V");
        // The portal can decline or remap our preferred shortcut. Only a
        // registered Windows binding tells us the actual double press.
        if cfg!(target_os = "windows")
            && self
                .global_hotkey
                .borrow()
                .as_ref()
                .is_some_and(|hotkey| hotkey.registration_error().is_none())
        {
            let shortcut = &self.settings.borrow().global_hotkey;
            let description = tr("clipboard_shortcut").replace("{shortcut}", shortcut);
            button.update_property(&[gtk::accessible::Property::Description(&description)]);
        } else {
            button.reset_property(gtk::AccessibleProperty::Description);
        }
    }

    fn reset_notice(&self) {
        if let Some(timer) = self.notice_timer.take() {
            timer.remove();
        }
        // GTK keeps the minimum height forced by a wrapped message.
        // Give it back when the message leaves, unless the user has
        // independently enlarged the shelf above that minimum.
        if let Some(before) = self.height_before_notice.take() {
            let (width, height) = self.shelf.default_size();
            if height > before && height <= self.shelf.measure(gtk::Orientation::Vertical, width).0
            {
                self.shelf.set_default_height(before);
            }
        }
        let temporary = self.model.borrow().is_temporary();
        self.notice.set_visible(temporary);
        if temporary {
            self.notice.set_text(tr("temporary_shelf"));
        }
    }

    fn report_write_error(self: &Rc<Self>, key: &str, error: std::io::Error) {
        eprintln!("yeet: {} {error}", tr(key));
        self.summoned_by_drag.set(false);
        self.cancel_pending_hide();
        self.show_notice(tr(key));
    }

    fn show_notice(self: &Rc<Self>, message: &str) {
        if !self.shelf_shown.get() {
            return;
        }
        self.reset_notice();
        self.height_before_notice
            .set(Some(self.shelf.default_height()));
        self.notice.set_text(message);
        self.notice.set_visible(true);
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(Duration::from_secs(4), move || {
            if let Some(ui) = weak.upgrade() {
                ui.notice_timer.take();
                ui.reset_notice();
            }
        });
        self.notice_timer.set(Some(timer));
    }

    /// Read through OLE: GTK's Win32 clipboard does not see files copied as
    /// `CF_HDROP`, nor the marks password managers put on secrets.
    #[cfg(target_os = "windows")]
    fn capture_clipboard(self: &Rc<Self>) {
        use platform::win32_dnd;

        if win32_dnd::clipboard_is_private() {
            eprintln!("yeet: clipboard capture skipped because the source marked it as sensitive");
            return;
        }
        let received = win32_dnd::read_clipboard().is_some_and(|incoming| {
            drop_target::receive_incoming(self, incoming, None) != Receipt::Unsupported
        });
        if !received {
            self.show_notice(tr("clipboard_empty"));
        }
    }

    #[cfg(not(target_os = "windows"))]
    fn capture_clipboard(self: &Rc<Self>) {
        let Some(display) = gdk::Display::default() else {
            return;
        };
        let clipboard = display.clipboard();
        if clipboard_is_sensitive(&clipboard) {
            eprintln!("yeet: clipboard capture skipped because the source marked it as sensitive");
            return;
        }
        let ui = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(value) = clipboard
                .read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT)
                .await
                && receive_drop(&ui, &value, None) != Receipt::Unsupported
            {
                return;
            }
            if let Ok(Some(texture)) = clipboard.read_texture_future().await
                && receive_drop(&ui, &texture.to_value(), None) != Receipt::Unsupported
            {
                return;
            }
            if let Ok(Some(text)) = clipboard.read_text_future().await
                && receive_drop(&ui, &text.to_value(), None) != Receipt::Unsupported
            {
                return;
            }
            ui.show_notice(tr("clipboard_empty"));
        });
    }
}

fn show_message(parent: &impl IsA<gtk::Window>, message: &str, detail: &str) {
    gtk::AlertDialog::builder()
        .message(message)
        .detail(detail)
        .buttons([tr("close")])
        .build()
        .show(Some(parent));
}

fn close_on_escape(window: &gtk::Window) {
    let keys = gtk::EventControllerKey::new();
    let window_for_keys = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            if let Some(window) = window_for_keys.upgrade() {
                window.close();
            }
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    window.add_controller(keys);
}

fn finish_shelf_hide(shelf: &gtk::ApplicationWindow) {
    if platform::uses_premapped_shelf() {
        platform::set_shelf_input_enabled(shelf, false);
        shelf.add_css_class("shelf-dormant");
        if let Some(child) = shelf.child() {
            child.set_opacity(0.0);
        }
    } else {
        shelf.set_visible(false);
    }
}

fn apply_theme(theme: Theme) {
    platform::set_theme(theme);
    let Some(settings) = gtk::Settings::default() else {
        return;
    };
    // Discover the 4.20 setting at runtime so packages can still use GTK 4.10.
    const SCHEME: &str = "gtk-interface-color-scheme";
    if let Some(property) = settings.find_property(SCHEME) {
        let nick = match theme {
            Theme::System => return settings.reset_property(SCHEME),
            Theme::Dark => "dark",
            Theme::Light => "light",
        };
        if let Some(value) = glib::EnumClass::with_type(property.value_type())
            .and_then(|values| values.to_value_by_nick(nick))
        {
            settings.set_property_from_value(SCHEME, &value);
            return;
        }
    }
    let dark = match theme {
        Theme::System => std::env::var("APPIMAGE_GTK_THEME").is_ok_and(|s| s.ends_with(":dark")),
        Theme::Dark => true,
        Theme::Light => false,
    };
    settings.set_gtk_application_prefer_dark_theme(dark);
}

fn next_pinned_index(items: &[ShelfItem], current: Option<usize>) -> Option<usize> {
    let start = current
        .map_or(0, |index| index.saturating_add(1))
        .min(items.len());
    (start..items.len())
        .chain(0..start)
        .find(|&i| items[i].pinned)
}

fn install_row_focus(list: &gtk::ListBox) {
    // GtkListBox keeps focus on a child button when the same row is
    // clicked again. Space over the name could then activate Remove.
    let click = gtk::GestureClick::new();
    click.set_button(gdk::BUTTON_PRIMARY);
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    click.connect_pressed(|click, _, x, y| {
        if let Some(target) = click
            .widget()
            .and_then(|w| w.pick(x, y, gtk::PickFlags::DEFAULT))
            && target.ancestor(gtk::Button::static_type()).is_none()
            && let Some(row) = target.ancestor(gtk::ListBoxRow::static_type())
            && row.focus_child().is_some()
        {
            row.grab_focus();
        }
    });
    list.add_controller(click);

    // Ctrl+A can also originate on a footer button such as Clear.
    // Keep the current revision when returning focus to the list.
    list.connect_select_all(|list| {
        let row = list
            .focus_child()
            .and_downcast::<gtk::ListBoxRow>()
            .or_else(|| list.selected_rows().into_iter().next())
            .or_else(|| list.row_at_index(0));
        if let Some(row) = row {
            row.grab_focus();
        }
    });
}

fn install_keyboard(ui: &Rc<Ui>) {
    // GtkListBox only collapses a multi-selection when focus actually
    // moves. Home on the first row would leave Delete armed for every row.
    // Leave range selection and button navigation to the focused widget.
    let navigation = gtk::EventControllerKey::new();
    navigation.set_propagation_phase(gtk::PropagationPhase::Capture);
    let owner = ui.clone();
    navigation.connect_key_pressed(move |_, key, _, modifiers| {
        // A stationary pointer over another row should not cover the
        // keyboard selection. Real pointer movement enables hints again.
        owner.suppress_row_hints.set(true);
        if !modifiers.contains(gdk::ModifierType::SHIFT_MASK)
            && let Some(KeyboardAction::Navigate(target)) = keyboard_action(key, modifiers)
            && gtk::prelude::GtkWindowExt::focus(&owner.shelf)
                .is_some_and(|focus| focus.is::<gtk::ListBoxRow>())
        {
            owner.navigate_items(target, false);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    ui.list.add_controller(navigation);

    let keys = gtk::EventControllerKey::new();
    // The focused row is unmapped until the first frame of the slide.
    // GTK stops propagation there, so catch early shortcuts on the way
    // down. Once mapped, give buttons and menus first use of the keys.
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let mapped = keys.clone();
    ui.list
        .connect_map(move |_| mapped.set_propagation_phase(gtk::PropagationPhase::Bubble));
    let unmapped = keys.clone();
    ui.list
        .connect_unmap(move |_| unmapped.set_propagation_phase(gtk::PropagationPhase::Capture));
    let ui_for_keys = ui.clone();
    keys.connect_key_pressed(move |_, key, _, modifiers| {
        if !ui_for_keys.shelf_shown.get() {
            return glib::Propagation::Proceed;
        }
        let Some(action) = keyboard_action(key, modifiers) else {
            return glib::Propagation::Proceed;
        };
        match action {
            // On XWayland Escape can arrive here before the compositor
            // cancels the drag. Leave the shelf ready for another attempt.
            KeyboardAction::Hide if ui_for_keys.drag_active.get() => {
                #[cfg(not(target_os = "windows"))]
                if let Some(drag) = ui_for_keys.current_drag.upgrade() {
                    drag_source::cancel_drag(&drag);
                }
            }
            KeyboardAction::Hide => ui_for_keys.hide(),
            KeyboardAction::Remove => ui_for_keys.remove_selected(),
            KeyboardAction::Restore => ui_for_keys.restore_last(),
            KeyboardAction::Preview => ui_for_keys.preview_selected(),
            KeyboardAction::Copy => ui_for_keys.copy_selected(),
            KeyboardAction::Paste => ui_for_keys.capture_clipboard(),
            KeyboardAction::SelectAll => ui_for_keys.list.emit_select_all(),
            KeyboardAction::Navigate(navigation) => ui_for_keys.navigate_items(
                navigation,
                modifiers.contains(gdk::ModifierType::SHIFT_MASK),
            ),
        }
        glib::Propagation::Stop
    });
    ui.shelf.add_controller(keys);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Navigation {
    Previous,
    Next,
    First,
    Last,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum KeyboardAction {
    Hide,
    Remove,
    Restore,
    Preview,
    Copy,
    Paste,
    SelectAll,
    Navigate(Navigation),
}

fn keyboard_action(key: gdk::Key, modifiers: gdk::ModifierType) -> Option<KeyboardAction> {
    // Wayland may still include a pointer button after dropping in a
    // different client. Only keyboard modifiers affect shelf shortcuts.
    if modifiers.intersects(
        gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::META_MASK
            | gdk::ModifierType::SUPER_MASK
            | gdk::ModifierType::HYPER_MASK,
    ) {
        return None;
    }
    if modifiers.contains(gdk::ModifierType::CONTROL_MASK) {
        return match key {
            gdk::Key::z | gdk::Key::Z if !modifiers.contains(gdk::ModifierType::SHIFT_MASK) => {
                Some(KeyboardAction::Restore)
            }
            gdk::Key::a | gdk::Key::A => Some(KeyboardAction::SelectAll),
            gdk::Key::c | gdk::Key::C => Some(KeyboardAction::Copy),
            gdk::Key::v | gdk::Key::V if !modifiers.contains(gdk::ModifierType::SHIFT_MASK) => {
                Some(KeyboardAction::Paste)
            }
            _ => None,
        };
    }
    match key {
        gdk::Key::Escape => Some(KeyboardAction::Hide),
        gdk::Key::Delete | gdk::Key::KP_Delete | gdk::Key::BackSpace => {
            Some(KeyboardAction::Remove)
        }
        gdk::Key::space | gdk::Key::Return | gdk::Key::KP_Enter => Some(KeyboardAction::Preview),
        gdk::Key::Up | gdk::Key::KP_Up => Some(KeyboardAction::Navigate(Navigation::Previous)),
        gdk::Key::Down | gdk::Key::KP_Down => Some(KeyboardAction::Navigate(Navigation::Next)),
        gdk::Key::Home | gdk::Key::KP_Home => Some(KeyboardAction::Navigate(Navigation::First)),
        gdk::Key::End | gdk::Key::KP_End => Some(KeyboardAction::Navigate(Navigation::Last)),
        _ => None,
    }
}

fn navigation_target(
    current: Option<usize>,
    item_count: usize,
    navigation: Navigation,
) -> Option<usize> {
    if item_count == 0 {
        return None;
    }
    let last = item_count - 1;
    Some(match navigation {
        Navigation::Previous => current.unwrap_or(0).min(last).saturating_sub(1),
        Navigation::Next => current.map_or(0, |index| index.saturating_add(1).min(last)),
        Navigation::First => 0,
        Navigation::Last => last,
    })
}

fn set_button_accessibility(button: &gtk::Button, label: &str, shortcuts: &str) {
    if shortcuts.is_empty() {
        button.update_property(&[gtk::accessible::Property::Label(label)]);
    } else {
        button.update_property(&[
            gtk::accessible::Property::Label(label),
            gtk::accessible::Property::KeyShortcuts(shortcuts),
        ]);
    }
}

fn update_selection_accessibility(list: &gtk::ListBox) {
    let mut child = list.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        if let Ok(row) = widget.downcast::<gtk::ListBoxRow>() {
            row.update_state(&[gtk::accessible::State::Selected(Some(row.is_selected()))]);
        }
    }
}

fn open_path(path: &Path) {
    // GIO finds no handler for a folder on Windows; the shell does.
    #[cfg(target_os = "windows")]
    let result = platform::open_path(path);
    #[cfg(not(target_os = "windows"))]
    let result = {
        // Pass the activation context so an existing file manager can
        // present the requested folder over the application behind us.
        let context = gdk::Display::default().map(|display| display.app_launch_context());
        gio::AppInfo::launch_default_for_uri(&gio::File::for_path(path).uri(), context.as_ref())
    };
    if let Err(error) = result {
        eprintln!("yeet: open failed: {error}");
    }
}

#[cfg(not(target_os = "windows"))]
fn clipboard_is_sensitive(clipboard: &gdk::Clipboard) -> bool {
    clipboard.formats().mime_types().iter().any(|mime| {
        let mime = mime.to_ascii_lowercase();
        mime.contains("password")
            || mime.contains("secret")
            || mime.contains("keepass")
            || mime.contains("1password")
            || mime.contains("bitwarden")
            || mime.contains("concealed")
    })
}

/// Set the shelf's background opacity.
///
/// The value lives in its own provider so changing it does not mean reparsing
/// the whole stylesheet, and takes effect on the open shelf immediately. Only
/// the single-class `.yeet-shelf` rule is written here: the dormant and
/// drop-active rules use two classes, so they keep winning on specificity no
/// matter what the user picks.
fn apply_shelf_opacity(percent: u8) {
    let alpha = f64::from(percent.clamp(MIN_SHELF_OPACITY, MAX_SHELF_OPACITY)) / 100.0;
    SHELF_BACKGROUND.with(|background| {
        background.load_from_data(&format!(
            ".yeet-shelf {{ background: alpha(@theme_bg_color, {alpha}); }}"
        ));
    });
}

fn install_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_data(
        "@define-color yeet_focus mix(@theme_selected_bg_color, @theme_text_color, 0.45);\n\
         .yeet-shelf { border: 1px solid alpha(@theme_selected_bg_color, 0.55); border-radius: 12px; }\n\
         .yeet-shelf .boxed-list, .yeet-shelf scrolledwindow, .yeet-shelf viewport { background: transparent; }\n\
         .yeet-content { min-width: 18em; }\n\
         .shelf-items { min-height: 7em; }\n\
         .yeet-content switch:not(:disabled) > slider { background: @theme_fg_color; }\n\
         .yeet-content switch:checked:not(:disabled) > slider { background: @theme_selected_fg_color; }\n\
         .yeet-shelf.shelf-dormant { background: transparent; border-color: transparent; }\n\
         .yeet-edge { background: alpha(@theme_selected_bg_color, 0.04); }\n\
         .yeet-edge:drop(active) { background: alpha(@theme_selected_bg_color, 0.65); }\n\
         .yeet-shelf.drop-active { border: 3px solid @theme_selected_bg_color; background: mix(@theme_bg_color, @theme_selected_bg_color, 0.16); }\n\
         .yeet-shelf.duplicate { border: 3px solid @warning_color; }\n\
         .boxed-list row.duplicate { background: mix(@theme_base_color, @warning_color, 0.30); outline: 3px solid @warning_color; outline-offset: -3px; }\n\
         .drag-preview { padding: 8px; border-radius: 10px; background: @theme_bg_color; border: 1px solid @theme_selected_bg_color; }\n\
         .drag-count { padding: 0 6px; min-height: 20px; border-radius: 10px; color: @theme_selected_fg_color; background: @theme_selected_bg_color; font-weight: bold; }\n\
         .shelf-footer, .shelf-header, .shelf-hint { background: alpha(@theme_bg_color, 0.90); border-radius: 8px; }\n\
         .shelf-hint { padding: 4px 8px; }\n\
         .boxed-list row { background: alpha(@theme_base_color, 0.90); border-radius: 8px; margin-bottom: 3px; transition: 160ms ease-in-out; }\n\
         .row-actions { opacity: 0.72; transition: opacity 160ms ease-in-out; }\n\
         .row-actions.has-pin, .row-actions.actions-revealed, .boxed-list row:selected .row-actions { opacity: 1; }\n\
         .row-actions.no-motion { transition: none; }\n\
         .row-action { min-width: 30px; min-height: 30px; padding: 3px; }\n\
         .touch-target { min-width: 32px; min-height: 32px; padding: 4px; }\n\
         .row-action:not(:disabled):not(.pinned), .shelf-header button:not(:disabled), .shelf-footer button:not(:disabled) { color: @theme_text_color; }\n\
         .row-action.pinned, .boxed-list row:selected .row-action.pinned { background: @theme_fg_color; color: @theme_bg_color; border-radius: 50%; }\n\
         .stack-handle, .context-action { min-height: 34px; }\n\
         .context-action { padding: 6px 10px; color: @theme_fg_color; }\n\
         .preview-source selection { background: @theme_text_color; color: @theme_base_color; }\n\
         .boxed-list row:selected { background: mix(@theme_base_color, @theme_selected_bg_color, 0.24); color: @theme_text_color; box-shadow: inset 4px 0 @yeet_focus; }\n\
         .yeet-shelf:not(.keyboard-active) .boxed-list row:selected { background: mix(@theme_base_color, @theme_text_color, 0.12); box-shadow: inset 2px 0 mix(@theme_base_color, @theme_text_color, 0.62); }\n\
         .boxed-list row:focus-visible, button:focus-visible, switch:focus-visible, spinbutton:focus-visible, dropdown:focus-visible, .preview-page:focus-visible, .shelf-grip:focus-visible { outline: 3px solid @yeet_focus; outline-offset: -3px; }\n\
         .row-action.pinned:focus-visible { outline-color: @theme_bg_color; }\n\
",
    );
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        SHELF_BACKGROUND.with(|background| {
            gtk::style_context_add_provider_for_display(
                &display,
                background,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edge_layout() -> EdgeLayout {
        EdgeLayout {
            edge: ScreenEdge::Right,
            strip_size: 6,
            strips: vec![EdgeStrip {
                connector: Some("DP-1".to_owned()),
                geometry: (0, 0, 2560, 1440),
                scale: 2,
            }],
        }
    }

    /// Every input the strips are built from has to be part of the comparison
    /// that decides whether to rebuild them, or a real change is skipped and
    /// the strips are left in the wrong place.
    #[test]
    fn every_edge_strip_input_forces_a_rebuild() {
        let live = edge_layout();

        let mut changed = edge_layout();
        changed.edge = ScreenEdge::Left;
        assert_ne!(live, changed, "the screen edge moves every strip");

        let mut changed = edge_layout();
        changed.strip_size = 12;
        assert_ne!(live, changed, "the strip size resizes every strip");

        let mut changed = edge_layout();
        changed.strips.clear();
        assert_ne!(live, changed, "disabling an output removes its strip");

        let mut changed = edge_layout();
        changed.strips[0].connector = Some("HDMI-1".to_owned());
        assert_ne!(live, changed, "a strip belongs to one named output");

        let mut changed = edge_layout();
        changed.strips[0].geometry = (0, 0, 1920, 1080);
        assert_ne!(live, changed, "a resized monitor needs a resized strip");

        let mut changed = edge_layout();
        changed.strips[0].scale = 1;
        assert_ne!(live, changed, "the scale factor sets the strip width");

        assert_eq!(live, edge_layout(), "an unchanged layout must not rebuild");
    }

    #[test]
    fn keyboard_shortcuts_cover_all_shelf_operations() {
        let none = gdk::ModifierType::empty();
        let control = gdk::ModifierType::CONTROL_MASK;

        assert_eq!(
            keyboard_action(gdk::Key::Down, none),
            Some(KeyboardAction::Navigate(Navigation::Next))
        );
        assert_eq!(
            keyboard_action(gdk::Key::Up, none),
            Some(KeyboardAction::Navigate(Navigation::Previous))
        );
        assert_eq!(
            keyboard_action(gdk::Key::Delete, none),
            Some(KeyboardAction::Remove)
        );
        assert_eq!(
            keyboard_action(gdk::Key::c, control),
            Some(KeyboardAction::Copy)
        );
        assert_eq!(
            keyboard_action(gdk::Key::v, control),
            Some(KeyboardAction::Paste)
        );
        assert_eq!(
            keyboard_action(gdk::Key::V, control),
            Some(KeyboardAction::Paste)
        );
        assert_eq!(keyboard_action(gdk::Key::v, none), None);
        assert_eq!(
            keyboard_action(gdk::Key::v, control | gdk::ModifierType::SHIFT_MASK),
            None
        );
        assert_eq!(
            keyboard_action(gdk::Key::v, control | gdk::ModifierType::ALT_MASK),
            None
        );
        assert_eq!(
            keyboard_action(gdk::Key::z, control),
            Some(KeyboardAction::Restore)
        );
        assert_eq!(keyboard_action(gdk::Key::z, none), None);
        assert_eq!(
            keyboard_action(gdk::Key::z, control | gdk::ModifierType::BUTTON1_MASK),
            Some(KeyboardAction::Restore)
        );
        assert_eq!(
            keyboard_action(gdk::Key::z, control | gdk::ModifierType::ALT_MASK),
            None
        );
        assert_eq!(
            keyboard_action(gdk::Key::z, control | gdk::ModifierType::SHIFT_MASK),
            None
        );
        assert_eq!(
            keyboard_action(gdk::Key::space, none),
            Some(KeyboardAction::Preview)
        );
        assert_eq!(
            keyboard_action(gdk::Key::Escape, none),
            Some(KeyboardAction::Hide)
        );
        assert_eq!(
            keyboard_action(gdk::Key::a, control),
            Some(KeyboardAction::SelectAll)
        );
    }

    #[test]
    fn pin_navigation_wraps_without_reordering_the_shelf() {
        let mut items: Vec<ShelfItem> = (0..205)
            .map(|idx| serde_json::from_value(serde_json::json!({"path":idx.to_string()})).unwrap())
            .collect();
        assert_eq!(next_pinned_index(&[], None), None);
        assert_eq!(next_pinned_index(&items, Some(0)), None);
        items[202].pinned = true;
        assert_eq!(next_pinned_index(&items, Some(202)), Some(202));
        items[204].pinned = true;
        for (current, expected) in [
            (None, 202),
            (Some(0), 202),
            (Some(202), 204),
            (Some(203), 204),
            (Some(204), 202),
            (Some(usize::MAX), 202),
        ] {
            assert_eq!(next_pinned_index(&items, current), Some(expected));
        }
    }

    #[test]
    fn navigation_stops_at_boundaries_and_handles_an_empty_shelf() {
        assert_eq!(navigation_target(None, 0, Navigation::Next), None);
        assert_eq!(navigation_target(None, 3, Navigation::Next), Some(0));
        assert_eq!(navigation_target(Some(0), 3, Navigation::Previous), Some(0));
        assert_eq!(navigation_target(Some(0), 3, Navigation::Last), Some(2));
        assert_eq!(navigation_target(Some(2), 3, Navigation::Next), Some(2));
        assert_eq!(navigation_target(Some(2), 3, Navigation::First), Some(0));
    }
}
