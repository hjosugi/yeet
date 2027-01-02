//! Preferences take effect after being saved. Changing language replaces
//! the controls in place so the dialog stays where the user put it.

use super::{Ui, apply_shelf_opacity, apply_theme, keyboard::close_on_escape};
use crate::platform;
use gtk::{gdk, prelude::*};
use std::collections::HashMap;
use std::rc::Rc;
use uuid::Uuid;
use yeet::i18n::{Language, set_language, tr};
use yeet::model::ShelfModel;
use yeet::settings::{
    HotkeyBinding, MAX_SHELF_OPACITY, MIN_SHELF_OPACITY, ScreenEdge, Settings, Theme,
};

const MAX_DIALOG_CONTENT: i32 = 720;

impl Ui {
    pub(super) fn show_settings(self: &Rc<Self>) {
        self.cancel_pending_hide();
        let window = gtk::Window::builder()
            .default_width(380)
            .resizable(false)
            .transient_for(&self.shelf)
            .modal(true)
            .build();
        close_on_escape(&window);
        self.populate_settings(&window, false);
        window.present();
    }

    fn populate_settings(self: &Rc<Self>, window: &gtk::Window, focus_language: bool) {
        window.set_title(Some(tr("settings_title")));
        let grid = gtk::Grid::builder()
            .row_spacing(14)
            .column_spacing(18)
            .margin_top(20)
            .margin_bottom(20)
            .margin_start(20)
            .margin_end(20)
            .build();
        grid.add_css_class("yeet-content");
        let settings = self.settings.borrow().clone();
        // Offered everywhere so the mode is discoverable, but only usable
        // where a drag can actually be noticed; the tooltip says which of the
        // two triggers this session has rather than leaving a dead switch.
        let watchable = platform::supports_drag_watch();
        let summon_on_drag = gtk::Switch::builder()
            .active(settings.summon_on_drag && watchable)
            .sensitive(watchable)
            .build();
        let summon_hint = tr(if watchable {
            "summon_on_drag_hint"
        } else {
            "summon_on_drag_unavailable"
        });
        summon_on_drag.set_tooltip_text(Some(summon_hint));
        summon_on_drag.update_property(&[gtk::accessible::Property::Description(summon_hint)]);
        let auto_hide = gtk::Switch::builder().active(settings.auto_hide).build();
        let restore = gtk::Switch::builder()
            .active(settings.restore_shelf)
            .build();
        let deduplicate_items = gtk::Switch::builder()
            .active(settings.deduplicate_items)
            .build();
        let stack_multi_drop = gtk::Switch::builder()
            .active(settings.stack_multi_drop)
            .build();
        let autostart = gtk::Switch::builder().active(settings.autostart).build();
        let strip = gtk::SpinButton::with_range(3.0, 16.0, 1.0);
        strip.set_value(settings.strip_size.into());
        let opacity =
            gtk::SpinButton::with_range(MIN_SHELF_OPACITY.into(), MAX_SHELF_OPACITY.into(), 1.0);
        opacity.set_value(settings.shelf_opacity.into());
        opacity.set_tooltip_text(Some(tr("shelf_opacity_hint")));
        let theme = gtk::DropDown::from_strings(&[tr("system"), tr("light"), tr("dark")]);
        let language = gtk::DropDown::from_strings(&[tr("system"), tr("english"), tr("japanese")]);
        let reduced_motion = gtk::Switch::builder()
            .active(settings.reduced_motion)
            .build();
        let edge = gtk::DropDown::from_strings(&[tr("left"), tr("right")]);
        edge.set_selected(u32::from(settings.edge == ScreenEdge::Right));
        if platform::supports_manual_placement() {
            let hint = tr("screen_edge_hint");
            edge.set_tooltip_text(Some(hint));
            edge.update_property(&[gtk::accessible::Property::Description(hint)]);
        }
        let disabled_outputs = gtk::Entry::new();
        disabled_outputs.set_text(&settings.disabled_outputs.join(", "));
        disabled_outputs.set_placeholder_text(Some(if cfg!(target_os = "windows") {
            "DISPLAY1, DISPLAY2"
        } else {
            "DP-1, HDMI-A-1"
        }));
        let global_hotkey = gtk::Entry::new();
        global_hotkey.set_hexpand(true);
        global_hotkey.set_text(&settings.global_hotkey);
        global_hotkey.set_placeholder_text(Some("Ctrl+Alt+Y"));
        global_hotkey.set_tooltip_text(Some(tr("global_hotkey_hint")));
        let global_hotkey_error = gtk::Label::new(None);
        global_hotkey_error.set_halign(gtk::Align::Start);
        global_hotkey_error.set_wrap(true);
        global_hotkey_error.add_css_class("error");
        // A fixed-size window does not grow on Windows: keep two lines free.
        global_hotkey_error.set_size_request(-1, 40);
        global_hotkey_error.set_xalign(0.);
        let apply_global_hotkey = gtk::Button::with_label(tr("apply"));
        apply_global_hotkey.set_sensitive(HotkeyBinding::parse(&settings.global_hotkey).is_ok());
        let global_hotkey_control = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        global_hotkey_control.append(&global_hotkey);
        global_hotkey_control.append(&apply_global_hotkey);
        if let Some(error) = self
            .global_hotkey
            .borrow()
            .as_ref()
            .and_then(platform::GlobalHotkey::registration_error)
        {
            global_hotkey_error.set_text(&global_hotkey_error_text(&error));
        }
        if watchable {
            add_setting_row(&grid, 0, tr("summon_on_drag"), &summon_on_drag);
        }
        add_setting_row(&grid, 1, tr("hide_when_empty"), &auto_hide);
        add_setting_row(&grid, 2, tr("restore_shelf"), &restore);
        add_setting_row(&grid, 3, tr("deduplicate_items"), &deduplicate_items);
        add_setting_row(&grid, 4, tr("stack_multi_drop"), &stack_multi_drop);
        add_setting_row(&grid, 5, tr("start_session"), &autostart);
        add_setting_row(&grid, 6, tr("screen_edge"), &edge);
        add_setting_row(&grid, 7, tr("edge_width"), &strip);
        add_setting_row(&grid, 8, tr("shelf_opacity"), &opacity);
        add_setting_row(&grid, 9, tr("theme"), &theme);
        add_setting_row(&grid, 10, tr("language"), &language);
        add_setting_row(&grid, 11, tr("reduced_motion"), &reduced_motion);
        let disabled_outputs_row = if cfg!(target_os = "windows") {
            add_setting_row(&grid, 12, tr("global_hotkey"), &global_hotkey_control);
            grid.attach(&global_hotkey_error, 0, 13, 2, 1);
            14
        } else {
            12
        };
        if !settings.disabled_outputs.is_empty()
            || gdk::Display::default().is_some_and(|d| d.monitors().n_items() > 1)
        {
            add_setting_row(
                &grid,
                disabled_outputs_row,
                tr("disabled_outputs"),
                &disabled_outputs,
            );
        }
        if !watchable && platform::uses_edge_strips() {
            let hint = gtk::Label::new(None);
            let update = move |hint: &gtk::Label, edge: &gtk::DropDown| {
                hint.set_text(tr(if edge.selected() == 0 {
                    "drag_left"
                } else {
                    "drag_right"
                }));
            };
            hint.set_wrap(true);
            hint.set_xalign(0.);
            update(&hint, &edge);
            grid.attach(&hint, 0, 0, 2, 1);
            edge.connect_selected_notify(move |edge| update(&hint, edge));
        }
        let restore_detail = restore_explanation();
        grid.insert_row(3);
        grid.attach(&restore_detail, 0, 3, 2, 1);
        self.describe_restore(&restore, &restore_detail);
        let viewport = gtk::Viewport::builder()
            .scroll_to_focus(false)
            .child(&grid)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(MAX_DIALOG_CONTENT)
            .child(&viewport)
            .build();
        // A change of just one line can cause the window manager to move
        // the dialog by a title bar on every language switch. Keep the
        // existing viewport and scroll translated rows into view.
        if let Some(previous) = window.child() {
            let height = previous.height().min(MAX_DIALOG_CONTENT);
            scroll.set_max_content_height(height);
            scroll.set_min_content_height(height);
        }
        window.set_child(Some(&scroll));

        // Apply on the next removal, so changing this switch on an
        // empty shelf does not hide its own settings dialog.
        self.bind_switch(&auto_hide, |s| &mut s.auto_hide);
        if watchable {
            self.bind_switch(&summon_on_drag, |s| &mut s.summon_on_drag);
        }
        {
            let ui = self.clone();
            restore.connect_active_notify(move |switch| {
                let active = switch.is_active();
                let previous = ui.settings.borrow().restore_shelf;
                if active == previous {
                    return;
                }
                if let Err(error) = ui.change_restore(active) {
                    switch.set_active(previous);
                    ui.describe_restore(switch, &restore_detail);
                    eprintln!("yeet: could not change restore setting: {error}");
                    restore_detail.set_visible_child_name("restore_failed");
                } else {
                    ui.describe_restore(switch, &restore_detail);
                }
            });
        }
        self.bind_switch(&deduplicate_items, |s| &mut s.deduplicate_items);
        self.bind_switch(&stack_multi_drop, |s| &mut s.stack_multi_drop);
        self.bind_switch(&reduced_motion, |s| &mut s.reduced_motion);
        self.bind_switch(&autostart, |s| &mut s.autostart);
        self.bind_number(&strip, |s| &mut s.strip_size);
        self.bind_number(&opacity, |s| &mut s.shelf_opacity);
        {
            let ui = self.clone();
            let edge_error = setting_error(&edge);
            edge_error.set_text(tr("position_save_failed"));
            edge.connect_selected_notify(move |dropdown| {
                let selected = if dropdown.selected() == 0 {
                    ScreenEdge::Left
                } else {
                    ScreenEdge::Right
                };
                let previous = ui.settings.borrow().edge;
                if previous == selected {
                    return;
                }
                let saved = ui.change_shelf_edge(selected);
                if !saved {
                    dropdown.set_selected(u32::from(previous == ScreenEdge::Right));
                }
                show_setting_error(&edge_error, !saved);
            });
        }
        if disabled_outputs.parent().is_some() {
            let ui = self.clone();
            let error = setting_error(&disabled_outputs);
            disabled_outputs.connect_notify_local(Some("text"), move |entry, _| {
                let mut next = ui.settings.borrow().clone();
                let previous = next.disabled_outputs.clone();
                next.disabled_outputs = entry.text().split(',').map(str::to_owned).collect();
                next.normalize();
                if previous != next.disabled_outputs && !ui.commit_setting(next, &error) {
                    entry.set_text(&previous.join(", "));
                }
            });
        }
        if cfg!(target_os = "windows") {
            let error_label = global_hotkey_error.clone();
            let apply_button = apply_global_hotkey.clone();
            global_hotkey.connect_changed(move |entry| {
                if let Err(error) = HotkeyBinding::parse(entry.text().as_str()) {
                    apply_button.set_sensitive(false);
                    error_label.set_text(&format!("{}: {error}", tr("global_hotkey_invalid")));
                } else {
                    apply_button.set_sensitive(true);
                    error_label.set_text("");
                }
            });

            let ui = self.clone();
            let error_label = global_hotkey_error.clone();
            let entry = global_hotkey.clone();
            apply_global_hotkey.connect_clicked(move |_| {
                match ui.change_shortcut(entry.text().as_str()) {
                    Ok(normalized) => {
                        if entry.text().as_str() != normalized {
                            entry.set_text(&normalized);
                        }
                        error_label.set_text("");
                    }
                    Err(error) => error_label.set_text(&error),
                }
                ui.update_hotkey_accessibility();
            });
            let apply_global_hotkey = apply_global_hotkey.clone();
            global_hotkey.connect_activate(move |_| apply_global_hotkey.emit_clicked());
        }
        self.bind_choice(
            &theme,
            [Theme::System, Theme::Light, Theme::Dark],
            |s| &mut s.theme,
            |ui, value| {
                apply_theme(value);
                ui.refresh_native_theme();
            },
        );
        let previous = window.downgrade();
        self.bind_choice(
            &language,
            [Language::System, Language::English, Language::Japanese],
            |s| &mut s.language,
            move |ui, value| {
                set_language(value);
                ui.apply_language();
                ui.refresh();
                if let Some(window) = previous.upgrade() {
                    ui.populate_settings(&window, true);
                }
            },
        );
        // The translated controls can have different heights. Follow
        // the selector itself instead of reusing an old scroll offset.
        if focus_language {
            language.add_tick_callback(|language, _| {
                if language.height() == 0 {
                    return glib::ControlFlow::Continue;
                }
                language.grab_focus();
                glib::ControlFlow::Break
            });
        }
    }

    fn describe_restore(&self, switch: &gtk::Switch, detail: &gtk::Stack) {
        let key = if self.model.borrow().is_temporary() {
            "restore_temporary"
        } else if switch.is_active() {
            "restore_shelf_hint"
        } else {
            "restore_off"
        };
        switch.update_property(&[gtk::accessible::Property::Description(tr(key))]);
        detail.set_visible_child_name(key);
    }

    fn change_restore(self: &Rc<Self>, active: bool) -> std::io::Result<()> {
        let resume = active && self.model.borrow().is_temporary();
        let replacements = persist_restore_change(
            &mut self.settings.borrow_mut(),
            &mut self.model.borrow_mut(),
            active,
            Settings::save,
        )?;
        if resume {
            self.remap_shelf_selections(&replacements);
            self.refresh();
        }
        Ok(())
    }

    fn change_shortcut(&self, text: &str) -> Result<String, String> {
        let binding = HotkeyBinding::parse(text)
            .map_err(|e| format!("{}: {e}", tr("global_hotkey_invalid")))?;
        let mut next = self.settings.borrow().clone();
        let previous = next.clone();
        next.global_hotkey = binding.normalized().to_owned();
        let register = || {
            let mut hotkey = self.global_hotkey.borrow_mut();
            let service = hotkey
                .as_mut()
                .ok_or_else(|| tr("global_hotkey_unavailable").to_owned())?;
            service
                .rebind(&next.global_hotkey)
                .map(|_| ())
                .map_err(|error| global_hotkey_error_text(&error))
        };
        if next.global_hotkey == previous.global_hotkey {
            // Retry registration after a conflict even if the spelling did not change.
            register()?;
        } else {
            save_with_action(
                &previous,
                &next,
                |settings| {
                    settings.save().map_err(|error| {
                        eprintln!("yeet: settings: {error}");
                        tr("setting_failed").to_owned()
                    })
                },
                register,
            )?;
            self.settings.borrow_mut().global_hotkey = next.global_hotkey.clone();
        }
        Ok(next.global_hotkey)
    }

    // Change a copy. A failed save must leave both the live behavior and
    // the previous setting intact, even after another control is edited.
    fn commit_setting(self: &Rc<Self>, next: Settings, error: &gtk::Label) -> bool {
        let previous = self.settings.borrow().clone();
        let result = save_with_action(&previous, &next, Settings::save, || {
            if previous.autostart != next.autostart {
                platform::set_autostart(next.autostart)?;
            }
            Ok(())
        });
        show_setting_error(error, result.is_err());
        if let Err(error) = result {
            eprintln!("yeet: settings: {error}");
            return false;
        }
        let watch = previous.summon_on_drag != next.summon_on_drag;
        let motion = previous.reduced_motion != next.reduced_motion;
        let opacity = previous.shelf_opacity != next.shelf_opacity;
        let edges = previous.strip_size != next.strip_size
            || previous.disabled_outputs != next.disabled_outputs;
        *self.settings.borrow_mut() = next;
        if watch {
            self.apply_drag_watch();
        }
        if motion {
            self.revealer
                .set_transition_duration(if self.settings.borrow().reduced_motion {
                    0
                } else {
                    180
                });
            self.refresh();
        }
        if opacity {
            apply_shelf_opacity(self.settings.borrow().shelf_opacity);
        }
        if edges {
            self.rebuild_edges(&self.app);
        }
        true
    }

    fn bind_switch(self: &Rc<Self>, switch: &gtk::Switch, field: fn(&mut Settings) -> &mut bool) {
        let ui = self.clone();
        let error = setting_error(switch);
        switch.connect_active_notify(move |switch| {
            let mut next = ui.settings.borrow().clone();
            let value = switch.is_active();
            let previous = std::mem::replace(field(&mut next), value);
            if value != previous && !ui.commit_setting(next, &error) {
                switch.set_active(previous);
            }
        });
    }

    fn bind_number<T>(self: &Rc<Self>, spin: &gtk::SpinButton, field: fn(&mut Settings) -> &mut T)
    where
        T: Copy + TryFrom<i32> + Into<f64> + PartialEq + 'static,
    {
        let ui = self.clone();
        let error = setting_error(spin);
        spin.connect_value_changed(move |spin| {
            let mut next = ui.settings.borrow().clone();
            let Ok(value) = T::try_from(spin.value_as_int()) else {
                return;
            };
            let previous = std::mem::replace(field(&mut next), value);
            if value != previous && !ui.commit_setting(next, &error) {
                spin.set_value(previous.into());
            }
        });
    }

    fn bind_choice<T: Copy + PartialEq + 'static>(
        self: &Rc<Self>,
        dropdown: &gtk::DropDown,
        values: [T; 3],
        field: fn(&mut Settings) -> &mut T,
        apply: impl Fn(&Rc<Ui>, T) + 'static,
    ) {
        let index = move |value| values.iter().position(|&v| v == value).unwrap_or(0) as u32;
        dropdown.set_selected(index(*field(&mut self.settings.borrow_mut())));
        let ui = self.clone();
        let error = setting_error(dropdown);
        dropdown.connect_selected_notify(move |dropdown| {
            let Some(&value) = values.get(dropdown.selected() as usize) else {
                return;
            };
            let mut next = ui.settings.borrow().clone();
            let previous = std::mem::replace(field(&mut next), value);
            if value == previous {
                return;
            }
            if ui.commit_setting(next, &error) {
                apply(&ui, value);
            } else {
                dropdown.set_selected(index(previous));
            }
        });
    }

    fn refresh_native_theme(&self) {
        platform::refresh_window_theme(self.shelf.upcast_ref());
        for edge in self.edges.borrow().iter() {
            platform::refresh_window_theme(edge);
        }
    }
}

fn global_hotkey_error_text(error: &platform::GlobalHotkeyError) -> String {
    match error {
        platform::GlobalHotkeyError::Invalid(detail) => {
            format!("{}: {detail}", tr("global_hotkey_invalid"))
        }
        platform::GlobalHotkeyError::Conflict {
            shortcut,
            previous_restored,
            ..
        } => format!(
            "{}: {shortcut} {}",
            tr("global_hotkey_conflict"),
            if *previous_restored {
                tr("global_hotkey_restored")
            } else {
                tr("global_hotkey_rollback_failed")
            }
        ),
        platform::GlobalHotkeyError::Unavailable(detail) => {
            format!("{} {detail}", tr("global_hotkey_unavailable"))
        }
    }
}

// Save before registering a shortcut, installing autostart or resuming
// a temporary shelf. Keep the old configuration if the action fails.
fn save_with_action<E>(
    previous: &Settings,
    next: &Settings,
    mut save: impl FnMut(&Settings) -> Result<(), E>,
    apply: impl FnOnce() -> Result<(), E>,
) -> Result<(), E> {
    save(next)?;
    if let Err(error) = apply() {
        save(previous)?;
        return Err(error);
    }
    Ok(())
}

// A failed settings write must never publish temporary items. If the
// subsequent merge fails, restore the previous launch behavior as well.
fn persist_restore_change(
    settings: &mut Settings,
    model: &mut ShelfModel,
    active: bool,
    save: impl FnMut(&Settings) -> std::io::Result<()>,
) -> std::io::Result<HashMap<Uuid, Uuid>> {
    let mut next = settings.clone();
    next.restore_shelf = active;
    let mut replacements = HashMap::new();
    save_with_action(settings, &next, save, || {
        if active {
            replacements = model.resume_saving_with_ids(settings.deduplicate_items)?;
        }
        Ok(())
    })?;
    settings.restore_shelf = active;
    Ok(replacements)
}

// Reserve the tallest translation so changing the setting never moves
// another switch under the pointer, even when the dialog is centered.
fn restore_explanation() -> gtk::Stack {
    let stack = gtk::Stack::new();
    for key in [
        "restore_shelf_hint",
        "restore_temporary",
        "restore_off",
        "restore_failed",
    ] {
        let label = gtk::Label::builder()
            .label(tr(key))
            .wrap(true)
            .xalign(0.)
            .yalign(0.)
            .build();
        if key == "restore_failed" {
            label.set_accessible_role(gtk::AccessibleRole::Alert);
        }
        stack.add_named(&label, Some(key));
    }
    stack
}

fn add_setting_row(grid: &gtk::Grid, row: i32, text: &str, control: &impl IsA<gtk::Widget>) {
    let label = gtk::Label::new(Some(text));
    label.set_halign(gtk::Align::Start);
    label.set_hexpand(true);
    label.set_wrap(true);
    // Japanese wraps between any two characters, leaving one-letter columns.
    label.set_natural_wrap_mode(gtk::NaturalWrapMode::None);
    label.set_xalign(0.);
    label.set_mnemonic_widget(Some(control));
    if control.as_ref().is::<gtk::Switch>() {
        control.as_ref().set_halign(gtk::Align::End);
        control.as_ref().set_valign(gtk::Align::Center);
    }
    grid.attach(&label, 0, row, 1, 1);
    grid.attach(control, 1, row, 1, 1);

    // A centered switch is shorter than the accompanying label at large
    // text scales. Keep the entire row visible when tabbing either way.
    let focus = gtk::EventControllerFocus::new();
    focus.connect_enter(move |_| reveal_row(&label));
    control.as_ref().add_controller(focus);
}

fn reveal_row(label: &gtk::Label) {
    if let Some(grid) = label.parent().and_downcast::<gtk::Grid>()
        && let Some(viewport) = grid.parent().and_downcast::<gtk::Viewport>()
        && let Some(adjustment) = viewport.vadjustment()
    {
        let row = label.allocation();
        let top = grid.margin_top() + row.y();
        let inset = grid.row_spacing() as i32 / 2;
        adjustment.clamp_page(
            f64::from(top - inset),
            f64::from(top + row.height() + inset),
        );
    }
}

fn show_setting_error(error: &gtk::Label, failed: bool) {
    if error.get_visible() == failed {
        return;
    }
    // Growing a centered dialog moves the retry target out from under
    // the pointer. Scroll only if the explanation falls below the fold.
    if let Some(scroll) = error
        .ancestor(gtk::ScrolledWindow::static_type())
        .and_downcast::<gtk::ScrolledWindow>()
    {
        if failed {
            scroll.set_max_content_height(scroll.height().clamp(1, MAX_DIALOG_CONTENT));
        } else {
            scroll.set_max_content_height(MAX_DIALOG_CONTENT);
        }
    }
    error.set_visible(failed);
    if failed {
        error.add_tick_callback(|label, _| {
            if label.height() == 0 {
                return glib::ControlFlow::Continue;
            }
            reveal_row(label);
            glib::ControlFlow::Break
        });
    }
}

// Place feedback directly below its control, including in a scrolled dialog.
// Empty rows occupy no space. A retry dismisses only its own error.
fn setting_error(control: &impl IsA<gtk::Widget>) -> gtk::Label {
    let error = gtk::Label::builder()
        .label(tr("setting_failed"))
        .wrap(true)
        .xalign(0.)
        .visible(false)
        .build();
    error.set_accessible_role(gtk::AccessibleRole::Alert);
    let widget = control.as_ref();
    let grid = widget
        .parent()
        .and_downcast::<gtk::Grid>()
        .expect("setting row");
    let (_, row, _, _) = grid.query_child(widget);
    grid.insert_row(row + 1);
    grid.attach(&error, 0, row + 1, 2, 1);
    error
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_failures_never_install_an_unsaved_binding_and_can_be_retried() {
        let old = Settings::default();
        let next = Settings {
            global_hotkey: "Ctrl+Alt+J".into(),
            ..old.clone()
        };
        let mut installed = old.global_hotkey.clone();
        let mut bind = || {
            installed.clone_from(&next.global_hotkey);
            Ok(())
        };
        assert_eq!(
            save_with_action(&old, &next, |_| Err("read only"), &mut bind),
            Err("read only")
        );
        assert_eq!(installed, old.global_hotkey);
        let mut disk = old.global_hotkey.clone();
        let mut save = |value: &Settings| {
            disk.clone_from(&value.global_hotkey);
            Ok(())
        };
        assert_eq!(
            save_with_action(&old, &next, &mut save, || Err("in use")),
            Err("in use")
        );
        assert_eq!(disk, old.global_hotkey);
        save_with_action(
            &old,
            &next,
            |s| {
                disk.clone_from(&s.global_hotkey);
                Ok::<(), &str>(())
            },
            || {
                installed.clone_from(&next.global_hotkey);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(installed, next.global_hotkey);
        assert_eq!(disk, next.global_hotkey);
    }

    #[test]
    fn restore_switch_keeps_temporary_items_private_until_both_writes_succeed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shelf.json");
        let mut saved = ShelfModel::empty(path.clone());
        saved.add_text("saved").unwrap();
        let before = std::fs::read(&path).unwrap();
        let mut model = ShelfModel::temporary(path.clone());
        model.add_text("temporary").unwrap();
        let pending = model.items()[0].clone();
        let mut settings = Settings {
            restore_shelf: false,
            ..Settings::default()
        };
        let denied = |_: &Settings| Err(std::io::ErrorKind::PermissionDenied.into());
        assert!(persist_restore_change(&mut settings, &mut model, true, denied).is_err());
        assert!(model.is_temporary() && !settings.restore_shelf);
        assert_eq!(std::fs::read(&path).unwrap(), before);

        let blocker = dir.path().join("shelf.json.tmp");
        std::fs::create_dir(&blocker).unwrap();
        let mut writes = Vec::new();
        assert!(
            persist_restore_change(&mut settings, &mut model, true, |s| {
                writes.push(s.restore_shelf);
                Ok(())
            })
            .is_err()
        );
        assert_eq!(writes, [true, false]);
        assert!(model.is_temporary() && !settings.restore_shelf);
        assert_eq!(model.items(), std::slice::from_ref(&pending));
        assert_eq!(std::fs::read(&path).unwrap(), before);

        std::fs::remove_dir(blocker).unwrap();
        persist_restore_change(&mut settings, &mut model, true, |_| Ok(())).unwrap();
        assert!(!model.is_temporary() && settings.restore_shelf);
        assert_eq!(
            ShelfModel::load(path).unwrap().items(),
            [pending, saved.items()[0].clone()]
        );
    }
}
