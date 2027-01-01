//! Compatibility with GDK's X11 drag target tracking and completion events.

use super::with_session;
use gdk4_x11::{X11Display, X11Surface, x11::xlib};
use gtk::{gdk, prelude::*};
use x11rb::connection::RequestConnection;
use x11rb::protocol::shape;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, Window};

pub fn watch_x11_drops(refused: impl Fn() + 'static) {
    let Some(display) = gdk::Display::default().and_downcast::<X11Display>() else {
        return;
    };
    let Some((root, shape_notify, finished)) = with_session(|s| {
        let shape_notify = s
            .connection
            .extension_information(shape::X11_EXTENSION_NAME)
            .ok()
            .flatten()
            .map(|ext| i32::from(ext.first_event + shape::NOTIFY_EVENT));
        // GTK before 4.24 emits dnd-finished even when XdndFinished reports
        // failure. Only protocol v5 defines the success bit.
        let finished =
            (gtk::minor_version() < 24).then_some(xlib::Atom::from(s.atoms.XdndFinished));
        (xlib::Window::from(s.root), shape_notify, finished)
    }) else {
        return;
    };
    // SAFETY: GDK owns this XEvent for the duration of the callback. Read
    // each union member only after checking the discriminant.
    unsafe {
        display.connect_xevent(move |display, event| {
            let Some(event) = event.as_ref() else {
                return glib::Propagation::Proceed;
            };
            if event.get_type() == xlib::ConfigureNotify
                && let Some(kind) = shape_notify
                && event.configure.event == root
                && event.configure.send_event == 0
                && X11Surface::lookup_for_display(display, event.configure.window).is_none()
            {
                invalidate_drop_region(display, &event.configure, kind);
            } else if event.get_type() == xlib::ClientMessage
                && let Some(finished) = finished
            {
                let message = &event.client_message;
                if message.message_type == finished
                    && message.format == 32
                    && message.data.get_long(1) & 1 == 0
                    && is_our_v5_drop(message.window as Window, message.data.get_long(0) as Window)
                {
                    refused();
                }
            }
            glib::Propagation::Proceed
        });
    }
}

// GDK updates a resized target's bounds but keeps its old input shape.
// In particular, Mutter can reuse a small Xdnd proxy for a much taller
// Wayland window. Tell only this GDK display to query the real shape again
// on the next hit test. No event is sent to the X server or the target.
fn invalidate_drop_region(display: &X11Display, change: &xlib::XConfigureEvent, kind: i32) {
    let mut event = xlib::XEvent { pad: [0; 24] };
    event.any = xlib::XAnyEvent {
        type_: kind,
        serial: change.serial,
        send_event: 1,
        display: change.display,
        window: change.window,
    };
    let ptr = std::ptr::from_mut(&mut event).cast::<std::ffi::c_void>();
    display.emit_by_name::<bool>("xevent", &[&ptr]);
}

fn is_our_v5_drop(source: Window, target: Window) -> bool {
    with_session(|s| {
        let owner = s
            .connection
            .get_selection_owner(s.atoms.XdndSelection)
            .ok()?;
        let version = s
            .connection
            .get_property(false, target, s.atoms.XdndAware, AtomEnum::ATOM, 0, 1)
            .ok()?;
        Some(owner.reply().ok()?.owner == source && version.reply().ok()?.value32()?.next()? >= 5)
    })
    .flatten()
    .unwrap_or(false)
}
