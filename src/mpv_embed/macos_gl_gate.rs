//! Serialize Apple OpenGL-on-Metal between GTK [`gdk::GLContext`] and our
//! [`super::macos_video_layer::RhinoMpvGlLayer`].
//!
//! gdk-macos and `CAOpenGLLayer` each own a CGL context. Concurrent
//! `make_current` / `glFlush` through `AppleMetalOpenGLRenderer` can SIGSEGV in
//! `GLRResourceList::addFence` (null at a small offset). Hold this gate across:
//! - GTK frame-clock paint (covers `gtk_gl_area_snapshot` → `gdk_gl_context_make_current`)
//! - `RhinoMpvGlLayer::display` on the CVDisplayLink thread
//! - every app `GLArea::make_current` that can overlap native video
//!
//! Same-thread re-entry is allowed (main-thread CA redraw during paint). Paint
//! holds nest, so an inner frame's `after-paint` does not drop an outer hold.
//! The display-link callback uses [`try_enter`] and skips the frame when GTK
//! already holds the gate — `CVDisplayLinkStop` waits for that callback, so a
//! blocking lock there deadlocks shutdown.
//!
//! Linux links the stub in `macos_gl_gate_stub.rs` so call sites stay cfg-free.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, TryLockError};

use glib::object::{IsA, ObjectExt};
use gtk::gdk;
use gtk::prelude::{GLAreaExt, WidgetExt};

static GATE: Mutex<()> = Mutex::new(());

thread_local! {
    static DEPTH: Cell<u32> = const { Cell::new(0) };
    /// The mutex guard lives here, not on a single [`GateGuard`], so dropping an
    /// outer guard while a nested one is alive cannot unlock early.
    static HELD: RefCell<Option<MutexGuard<'static, ()>>> = const { RefCell::new(None) };
    static REALIZE_HOLD: RefCell<Option<GateGuard>> = const { RefCell::new(None) };
}

const BOUND_KEY: &str = "rhino-macos-gl-gate";
const WIDGET_KEY: &str = "rhino-macos-gl-gate-widget";

struct PaintHold {
    depth: u32,
    guard: Option<GateGuard>,
}

/// RAII lock. Nested `enter` on the same thread does not re-lock the mutex.
pub struct GateGuard;

fn depth() -> u32 {
    DEPTH.with(|d| d.get())
}

fn bump(outer: Option<MutexGuard<'static, ()>>) -> GateGuard {
    DEPTH.with(|d| {
        let n = d.get();
        if n == 0 {
            HELD.with(|h| *h.borrow_mut() = outer);
            d.set(1);
        } else {
            d.set(n + 1);
        }
    });
    GateGuard
}

/// Acquire the cross-context gate (reentrant on the calling thread).
pub fn enter() -> GateGuard {
    if depth() > 0 {
        return bump(None);
    }
    bump(Some(GATE.lock().unwrap_or_else(|p| p.into_inner())))
}

/// Like [`enter`], but return `None` when another thread holds the gate.
pub fn try_enter() -> Option<GateGuard> {
    if depth() > 0 {
        return Some(bump(None));
    }
    let outer = match GATE.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => return None,
    };
    Some(bump(Some(outer)))
}

impl Drop for GateGuard {
    fn drop(&mut self) {
        DEPTH.with(|d| {
            let n = d.get().saturating_sub(1);
            d.set(n);
            if n == 0 {
                HELD.with(|h| h.borrow_mut().take());
            }
        });
    }
}

/// Hold the gate across GTK's default `create-context` handler.
///
/// That signal is `RUN_LAST`: this handler runs first, then GTK realizes the
/// `GdkGLContext` (which can `make_current` / flush). [`release_realize_hold`]
/// drops it from the widget's `realize` handler.
pub fn hold_realize() {
    REALIZE_HOLD.with(|slot| {
        if slot.borrow().is_none() {
            *slot.borrow_mut() = Some(enter());
        }
    });
}

/// Drop a hold taken by [`hold_realize`].
pub fn release_realize_hold() {
    REALIZE_HOLD.with(|slot| slot.borrow_mut().take());
}

/// Make `area` current under the gate. Keep the returned guard for any follow-on GL.
pub fn make_current(area: &impl GLAreaExt) -> GateGuard {
    let g = enter();
    area.make_current();
    g
}

fn clock_already_bound(clock: &gdk::FrameClock) -> bool {
    unsafe { clock.data::<u8>(BOUND_KEY) }.is_some()
}

fn mark_clock_bound(clock: &gdk::FrameClock) {
    unsafe {
        clock.set_data(BOUND_KEY, 1u8);
    }
}

fn paint_before(held: &RefCell<PaintHold>) {
    let mut hold = held.borrow_mut();
    if hold.depth == 0 {
        hold.guard = Some(enter());
    }
    hold.depth = hold.depth.saturating_add(1);
}

fn paint_after(held: &RefCell<PaintHold>) {
    let mut hold = held.borrow_mut();
    hold.depth = hold.depth.saturating_sub(1);
    if hold.depth == 0 {
        hold.guard.take();
    }
}

fn wire_paint_signals(clock: &gdk::FrameClock, held: Rc<RefCell<PaintHold>>) {
    let before = Rc::clone(&held);
    clock.connect_before_paint(move |_| paint_before(&before));
    let after = Rc::clone(&held);
    clock.connect_after_paint(move |_| paint_after(&after));
}

/// Hold the gate for every GDK paint on `clock` (idempotent per clock).
fn bind_frame_clock(clock: &gdk::FrameClock) {
    if clock_already_bound(clock) {
        return;
    }
    mark_clock_bound(clock);
    wire_paint_signals(
        clock,
        Rc::new(RefCell::new(PaintHold {
            depth: 0,
            guard: None,
        })),
    );
}

fn bind_clock_if_any(widget: &gtk::Widget) -> bool {
    let Some(clock) = widget.frame_clock() else {
        return false;
    };
    bind_frame_clock(&clock);
    true
}

fn widget_bind_armed(widget: &gtk::Widget) -> bool {
    unsafe { widget.data::<u8>(WIDGET_KEY) }.is_some()
}

fn mark_widget_bind_armed(widget: &gtk::Widget) {
    unsafe {
        widget.set_data(WIDGET_KEY, 1u8);
    }
}

/// Bind the widget's frame clock when available; retry on `map` / idle if needed.
pub fn bind_widget_paint(widget: &impl IsA<gtk::Widget>) {
    let widget = widget.as_ref();
    if bind_clock_if_any(widget) {
        return;
    }
    if widget_bind_armed(widget) {
        return;
    }
    mark_widget_bind_armed(widget);
    widget.connect_map(warn_if_unbound);
    if widget.is_mapped() {
        let w_idle = widget.clone();
        glib::idle_add_local_once(move || warn_if_unbound(&w_idle));
    }
}

fn warn_if_unbound(widget: &gtk::Widget) {
    if bind_clock_if_any(widget) {
        return;
    }
    eprintln!("[rhino] video-layer: GL gate has no frame clock");
}

#[cfg(test)]
mod tests {
    use super::enter;

    #[test]
    fn outer_drop_keeps_lock_until_depth_zero() {
        let outer = enter();
        let inner = enter();
        drop(outer);
        let blocked = std::thread::spawn(|| super::GATE.try_lock().is_err())
            .join()
            .expect("join");
        assert!(blocked);
        drop(inner);
        assert!(super::GATE.try_lock().is_ok());
    }
}
