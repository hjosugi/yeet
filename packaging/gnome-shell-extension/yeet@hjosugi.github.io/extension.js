// Keep Yeet's windows above everything else and pinned to the screen edge.
//
// Yoink's whole premise is that the shelf stays reachable while you drag from
// another application. Wayland gives a client no say over stacking or position,
// and Mutter implements no layer-shell protocol, so on GNOME that guarantee can
// only come from the compositor side — which is this extension. Yeet detects
// whether it is enabled and, when it is not, restarts itself on XWayland where
// `_NET_WM_STATE_ABOVE` and dock windows achieve the same thing.

import GLib from 'gi://GLib';
import Gio from 'gi://Gio';
import Meta from 'gi://Meta';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const APP_ID = 'io.github.hjosugi.Yeet';
const EDGE_TITLE = 'Yeet edge';
// Leave a small gap between the shelf and the screen edge.
const SHELF_MARGIN = 8;

export default class YeetShelfExtension extends Extension {
    enable() {
        this._tracked = new Map();
        this._focusId = 0;

        this._created = global.display.connect('window-created', (_display, window) =>
            this._track(window));
        // Changing text size or moving a panel changes the work area
        // without necessarily recreating the strip or resizing the monitor.
        this._areas = global.display.connect('workareas-changed', () => {
            let edge;
            for (const actor of global.get_window_actors()) {
                const window = actor.meta_window;
                if (actor.mapped && this._isYeet(window) && !window.get_transient_for() &&
                    [EDGE_TITLE, 'Yeet'].includes(window.get_title())) {
                    edge ??= this._preferredEdge();
                    this._place(window, edge);
                }
            }
        });
        // A shelf can already exist when the extension is enabled mid-session.
        for (const actor of global.get_window_actors()) {
            if (actor.mapped)
                this._apply(actor.meta_window);
            else if (actor.meta_window)
                this._track(actor.meta_window);
        }
    }

    disable() {
        global.display.disconnect(this._created);
        global.display.disconnect(this._areas);
        if (this._focusId)
            GLib.Source.remove(this._focusId);
        for (const window of this._tracked.keys())
            this._untrack(window);
    }

    _untrack(window) {
        for (const id of this._tracked.get(window))
            window.disconnect(id);
        this._tracked.delete(window);
    }

    _isYeet(window) {
        if (!window)
            return false;
        if (window.get_gtk_application_id() === APP_ID)
            return true;
        const wmClass = window.get_wm_class() ?? '';
        return wmClass.toLowerCase() === APP_ID.toLowerCase();
    }

    // At window-created a Wayland client may not have supplied either its
    // identity or its frame. Wait for both, even for an apparently unrelated
    // window, and forget windows destroyed before their first map.
    _track(window) {
        if (this._tracked.has(window))
            return;
        const shown = window.connect('shown', () => {
            this._untrack(window);
            this._apply(window);
        });
        const unmanaged = window.connect('unmanaged', () => this._untrack(window));
        this._tracked.set(window, [shown, unmanaged]);
    }

    // Mutter can focus the strip both on map and after the shelf closes.
    // Give the most recently used visible window its keyboard back, unless
    // the user or the compositor has already chosen another destination.
    _returnEdgeFocus(window) {
        if (this._focusId)
            GLib.Source.remove(this._focusId);
        this._focusId = GLib.idle_add(GLib.PRIORITY_DEFAULT_IDLE, () => {
            this._focusId = 0;
            if (global.display.focus_window !== window)
                return GLib.SOURCE_REMOVE;
            const workspace = global.workspace_manager.get_active_workspace();
            const previous = global.display.get_tab_list(Meta.TabList.NORMAL, workspace)
                .find(w => w.located_on_workspace(workspace) && w.showing_on_its_workspace() &&
                    w.get_compositor_private()?.mapped &&
                    !(w.get_title() === EDGE_TITLE && this._isYeet(w)));
            previous?.activate(global.get_current_time());
            return GLib.SOURCE_REMOVE;
        });
    }

    _apply(window) {
        if (!window)
            return;
        // Mutter centers previews and dialogs on their parent. At either
        // screen edge that can put the close button outside the work area.
        const parent = window.get_transient_for();
        if (parent) {
            if (this._isYeet(parent) && parent.get_pid() === window.get_pid()) {
                const area = parent.get_work_area_for_monitor(parent.get_monitor());
                const frame = window.get_frame_rect();
                const x = Math.max(area.x, Math.min(frame.x, area.x + area.width - frame.width));
                const y = Math.max(area.y, Math.min(frame.y, area.y + area.height - frame.height));
                if (x !== frame.x || y !== frame.y)
                    window.move_frame(false, x, y);
            }
            return;
        }
        if (!this._isYeet(window))
            return;
        window.make_above();
        window.stick();

        // Moving the strip or changing the monitor scale recreates it
        // while the shelf stays mapped. Recompute the gap in logical
        // coordinates so repeated scale changes don't shift the shelf.
        const edge = this._preferredEdge();
        if (window.get_title() === EDGE_TITLE) {
            if (!this._tracked.has(window)) {
                const focus = window.connect('focus', () => this._returnEdgeFocus(window));
                const unmanaged = window.connect('unmanaged', () => this._untrack(window));
                this._tracked.set(window, [focus, unmanaged]);
                if (global.display.focus_window === window)
                    this._returnEdgeFocus(window);
            }
            for (const actor of global.get_window_actors()) {
                const other = actor.meta_window;
                if (actor.mapped && other !== window && this._isYeet(other) &&
                    other.get_title() === 'Yeet')
                    this._place(other, edge);
            }
        }
        this._place(window, edge);
        // The revealed shelf can grow after the panel or strip settles,
        // especially with large text. Keep the strip accessible throughout.
        if (window.get_title() === 'Yeet' && !this._tracked.has(window)) {
            const resized = window.connect('size-changed', () =>
                this._place(window, this._preferredEdge()));
            // Mutter can restore an earlier position *after* workareas-changed
            // when large text is turned off, without resizing the shelf again.
            // Correct only a shelf at the edge, leaving manual moves alone.
            const moved = window.connect('position-changed', () => {
                const area = window.get_work_area_for_monitor(window.get_monitor());
                const frame = window.get_frame_rect();
                if (frame.width + 2 * SHELF_MARGIN > area.width)
                    return;
                const right = area.x + area.width - frame.width;
                if (frame.x <= area.x + SHELF_MARGIN || frame.x >= right - SHELF_MARGIN)
                    this._placeShelf(window, area, frame, frame.x >= right - SHELF_MARGIN);
            });
            const unmanaged = window.connect('unmanaged', () => this._untrack(window));
            this._tracked.set(window, [resized, moved, unmanaged]);
        }
    }

    _place(window, edge) {
        const monitor = window.get_monitor();
        // The work area excludes the top bar and dock, so the shelf lands
        // beside them rather than underneath.
        const area = window.get_work_area_for_monitor(monitor);
        const frame = window.get_frame_rect();
        const onRight = edge !== 'left';

        if (window.get_title() === EDGE_TITLE) {
            const width = Math.max(frame.width, 1);
            const x = onRight ? area.x + area.width - width : area.x;
            window.move_resize_frame(false, x, area.y, width, area.height);
            return;
        }
        this._placeShelf(window, area, frame, onRight);
    }

    _placeShelf(window, area, frame, onRight) {
        const x = onRight
            ? area.x + area.width - frame.width - SHELF_MARGIN
            : area.x + SHELF_MARGIN;
        const y = area.y + Math.max(0, Math.floor((area.height - frame.height) / 2));
        if (x !== frame.x || y !== frame.y)
            window.move_frame(false, x, y);
    }

    // Read the edge from Yeet's own settings so the two agree. Any problem
    // reading it falls back to the application's default rather than failing.
    _preferredEdge() {
        const path = GLib.build_filenamev([
            GLib.get_user_config_dir(), 'yeet', 'settings.json',
        ]);
        try {
            const [ok, contents] = Gio.File.new_for_path(path).load_contents(null);
            if (!ok)
                return 'right';
            const settings = JSON.parse(new TextDecoder().decode(contents));
            return settings.edge === 'left' ? 'left' : 'right';
        } catch {
            return 'right';
        }
    }
}
