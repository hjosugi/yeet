//! Selection feedback and the scope of a drag from the shelf.

use super::drag_source::SelectionContent;
use gtk::{pango, prelude::*};
use yeet::i18n::tr;

pub(super) struct ShelfCount {
    pub(super) widget: gtk::Stack,
    total: gtk::Label,
    selected: gtk::Label,
    as_files: gtk::Label,
    widest_selection: gtk::Label,
}

impl ShelfCount {
    pub(super) fn new() -> Self {
        // The first selection can arrive halfway through the slide.
        // Measure all translated headings in the current font before
        // opening the shelf. A character count can underestimate either.
        let widget = gtk::Stack::new();
        widget.set_hexpand(true);
        widget.set_accessible_role(gtk::AccessibleRole::Status);
        let total = gtk::Label::new(None);
        let selected = gtk::Label::new(None);
        let as_files = gtk::Label::new(None);
        // Reserve the largest selection before opening. Tabular figures
        // keep 1 and 8 the same width, even at high text scales.
        let widest_selection = gtk::Label::new(None);
        let numbers = pango::AttrList::new();
        numbers.insert(pango::AttrFontFeatures::new("tnum"));
        for label in [&total, &selected, &as_files, &widest_selection] {
            label.set_attributes(Some(&numbers));
            label.set_xalign(0.0);
            label.set_justify(gtk::Justification::Center);
            widget.add_child(label);
        }
        Self {
            widget,
            total,
            selected,
            as_files,
            widest_selection,
        }
    }

    pub(super) fn update(&self, count: usize, total: usize, content: &SelectionContent) {
        self.total
            .set_text(&tr("shelf_total").replace("{count}", &total.to_string()));
        let mut description = if count == 0 {
            yeet::i18n::shelf_count(total)
        } else {
            tr("selection_count")
                .replace("{selected}", &count.to_string())
                .replace("{total}", &total.to_string())
        };
        if let Some(hint) = content.hint() {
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
        self.as_files
            .set_text(&tr("shelf_selected_files").replace("{count}", &count.to_string()));
        self.widest_selection
            .set_text(&tr("shelf_selected_files").replace("{count}", &total.to_string()));
        self.widget.set_visible_child(if count == 0 {
            &self.total
        } else if content.mixed_files() {
            &self.as_files
        } else {
            &self.selected
        });
    }
}
