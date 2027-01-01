//! Drag an excerpt as UTF-8 without changing the original or the selection.

use crate::ui::drag_source;
use gtk::gdk::{self, EventType, ModifierType};
use gtk::prelude::*;
use std::cell::Cell;
use std::rc::Rc;
use yeet::model::excerpt_line;

pub(super) fn attach(window: &gtk::Window, view: &gtk::TextView) {
    // Escape can reach the preview before XWayland cancels the drag.
    // Closing the preview would let mouseup deliver the text anyway.
    let active = Rc::new(glib::WeakRef::<gdk::Drag>::new());
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let current = active.clone();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape
            && let Some(drag) = current.upgrade()
        {
            drag_source::cancel_drag(&drag);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);

    // Leave clicks, Shift+click and making a new selection to GtkTextView.
    // Its built-in drag can append a NUL between XWayland and Firefox.
    // Intercept only the motion that starts dragging an existing selection.
    let origin = Cell::new(None);
    let controller = gtk::EventControllerLegacy::new();
    controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    controller.connect_event(move |controller, event| {
        let Some(view) = controller.widget().and_downcast::<gtk::TextView>() else {
            return glib::Propagation::Proceed;
        };
        match event.event_type() {
            EventType::ButtonPress => origin.set(selection_press(&view, event)),
            EventType::ButtonRelease => origin.set(None),
            EventType::MotionNotify
                if event.modifier_state().contains(ModifierType::BUTTON1_MASK) =>
            {
                if let Some(drag) = drag_passage(&view, event, origin.get()) {
                    origin.set(None);
                    track_drag(&active, &drag);
                    return glib::Propagation::Stop;
                }
            }
            _ => {}
        }
        glib::Propagation::Proceed
    });
    view.add_controller(controller);
}

// Only the gesture before release is cancellable. The destination can
// finish reading the content after another drag has already started.
fn track_drag(active: &Rc<glib::WeakRef<gdk::Drag>>, drag: &gdk::Drag) {
    active.set(Some(drag));
    let current = active.clone();
    drag.connect_cancel(move |drag, _| {
        if current.upgrade().as_ref() == Some(drag) {
            current.set(None);
        }
        drag.drop_done(false);
    });
    let current = active.clone();
    drag.connect_drop_performed(move |_| current.set(None));
    drag.connect_dnd_finished(|drag| drag.drop_done(true));
}

fn selection_press(view: &gtk::TextView, event: &gdk::Event) -> Option<(f64, f64)> {
    if event.downcast_ref::<gdk::ButtonEvent>()?.button() != gdk::BUTTON_PRIMARY
        || event.modifier_state().contains(ModifierType::SHIFT_MASK)
        || event.is_pointer_emulated()
    {
        return None;
    }
    let (start, end) = view.buffer().selection_bounds()?;
    // Events use surface coordinates. Account for window decorations,
    // the header and scrolling before testing the selected characters.
    let (x, y) = event.position()?;
    let native = view.native()?;
    let (dx, dy) = native.surface_transform();
    let point = gtk::graphene::Point::new((x - dx) as f32, (y - dy) as f32);
    let local = native.compute_point(view, &point)?;
    let (bx, by) = view.window_to_buffer_coords(
        gtk::TextWindowType::Text,
        local.x() as i32,
        local.y() as i32,
    );
    view.iter_at_location(bx, by)?
        .in_range(&start, &end)
        .then_some((x, y))
}

fn drag_passage(
    view: &gtk::TextView,
    event: &gdk::Event,
    origin: Option<(f64, f64)>,
) -> Option<gdk::Drag> {
    let (x, y) = origin?;
    let (to_x, to_y) = event.position()?;
    if !view.drag_check_threshold(x as i32, y as i32, to_x as i32, to_y as i32) {
        return None;
    }
    let (start, end) = view.buffer().selection_bounds()?;
    let text = start.visible_text(&end);
    let content = drag_source::text_content(&glib::Bytes::from(text.as_bytes()));
    let drag = gdk::Drag::begin(
        &event.surface()?,
        &event.device()?,
        &content,
        gdk::DragAction::COPY,
        to_x - x,
        to_y - y,
    )?;
    let label = gtk::Label::new(Some(&excerpt_line(&text, 36)));
    label.add_css_class("drag-preview");
    gtk::DragIcon::for_drag(&drag).set_child(Some(&label));
    Some(drag)
}
