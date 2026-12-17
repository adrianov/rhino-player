//! Non-macOS stand-in for [`super::macos_gl_gate`] so GTK call sites stay cfg-free.

use glib::object::IsA;
use gtk::prelude::GLAreaExt;

/// No-op guard (API parity with the macOS gate).
pub struct GateGuard;

pub fn make_current(area: &impl GLAreaExt) -> GateGuard {
    area.make_current();
    GateGuard
}

pub fn bind_widget_paint(_widget: &impl IsA<gtk::Widget>) {}

pub fn hold_realize() {}

pub fn release_realize_hold() {}
