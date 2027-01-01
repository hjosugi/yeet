//! Selection feedback and the scope of a drag from the shelf.

use gtk::prelude::*;
use yeet::i18n::tr;

pub(super) struct ShelfCount {
    pub(super) widget: gtk::Stack,
    total: gtk::Label,
    selected: gtk::Label,
}

impl ShelfCount {
    pub(super) fn new() -> Self {
        // The first selection can arrive halfway through the slide.
        // Measure both translated headings in the current font before
        // opening the shelf. A character count can underestimate either.
        let widget = gtk::Stack::new();
        widget.set_hexpand(true);
        widget.set_accessible_role(gtk::AccessibleRole::Status);
        let total = gtk::Label::new(None);
        let selected = gtk::Label::new(None);
        for label in [&total, &selected] {
            label.set_xalign(0.0);
            label.set_justify(gtk::Justification::Center);
            widget.add_child(label);
        }
        Self {
            widget,
            total,
            selected,
        }
    }

    pub(super) fn update(&self, count: usize, total: usize, hint: Option<&str>) {
        self.total
            .set_text(&tr("shelf_total").replace("{count}", &total.to_string()));
        let mut description = if count == 0 {
            yeet::i18n::shelf_count(total)
        } else {
            tr("selection_count")
                .replace("{selected}", &count.to_string())
                .replace("{total}", &total.to_string())
        };
        if let Some(hint) = hint {
            description.push('\n');
            description.push_str(hint);
        }
        if count > 1 && count < total {
            description.push('\n');
            description.push_str(tr("drag_selected_hint"));
        }
        self.widget.set_tooltip_text(Some(&description));
        self.widget
            .update_property(&[gtk::accessible::Property::Label(&description)]);
        self.selected
            .set_text(&tr("shelf_selected").replace("{count}", &count.to_string()));
        self.widget.set_visible_child(if count == 0 {
            &self.total
        } else {
            &self.selected
        });
    }
}
