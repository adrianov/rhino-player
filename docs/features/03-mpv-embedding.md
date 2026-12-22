# mpv embed: render context and video surface

---
status: done
priority: p0
layers: [playback, ui]
related: [02, 14, 17, 18, 26, 32, 41]
---

## Use cases
- Video and audio render inside the app window on typical Linux desktops.
- Users get standard mpv behaviour without a second player window.
- Resume picks up watch positions across launches for the same paths.
- Brief storage delays do not freeze the picture during local playback.

## Description
mpv is embedded with `vo=libmpv` and an OpenGL render context bound to a `gtk::GLArea`. Y is flipped on draw; the framebuffer binding is read on each render. Repaints are triggered by mpv’s `render-update` callback. mpv events arrive through a wakeup callback that hops to the GTK main thread and drains `wait_event(0)` until empty; the app reacts to property changes (`time-pos`, `duration`, `pause`, `path`, …) instead of polling.

The XDG config tree owns its own `watch_later` directory so resume keys match real paths. Natural end-of-playback (EOF or within ~3s of a known `duration`) clears the watch-later sidecar and SQLite resume so the next open starts at zero. The playback engine keeps a deeper packet buffer than the local-file default, so a short stall on a slow or idle disk is absorbed without pausing the picture.

## Behavior

```gherkin
@status:done @priority:p0 @layer:playback @area:embed
Feature: Embedded mpv video surface

  Scenario: Resume after partial playback
    Given save-position-on-quit is on and watch-later-dir points at the app config directory
    When the user quits the app while a local file is paused mid-stream
    Then a sidecar file appears in watch-later-dir
    And reopening the same path resumes from the saved time

  Scenario: Natural EOF clears resume
    Given a local file is playing
    When playback reaches natural end (EOF or within ~3s of duration)
    Then the watch-later sidecar for that path is removed
    And SQLite time_pos for that path is cleared

  Scenario: Idle state shows no opaque playback frame
    Given no media is loaded
    When the empty state applies per shell rules
    Then the GL surface shows the documented idle presentation, not an opaque last frame

  Scenario: Paused seek with VapourSynth vf
    Given vf contains a vapoursynth filter chain and the player is paused
    When the user seeks
    Then the app temporarily clears the vf so a normal still frame renders
    And Smooth 60 is reapplied on the next unpause if the preference remains enabled

  Scenario: Property events drive UI without a transport poll
    Given mpv events arrive via the wakeup callback
    When time-pos, pause, duration, or path change
    Then the relevant UI control updates in response to that event only
    And no polling timer rewrites the same value

  Scenario: Playback surface covers the content area
    Given a video is playing
    And the player is windowed
    When the video surface is displayed
    Then the video surface covers the full content area beneath the chrome
    And empty bands from surface geometry do not separate the video surface from the content edges

  Scenario: Busy interface does not freeze video
    Given a video is playing
    When the interface is briefly busy (for example while the seek-bar preview loads)
    Then video frames keep advancing at their normal pace
    And the playback engine drops no frames because of the busy interface

  Scenario: Brief storage delay does not pause playback
    Given a local video is playing
    When the storage device stalls for a few seconds
    Then playback continues from the buffered packets
    And the picture does not freeze waiting for the disk
```

## Notes
- Render context: `libmpv2` `RenderContext`, OpenGL init via `src/mpv_embed/gl_platform.rs`: Linux uses EGL `eglGetProcAddress` + `libGL` for `GL_FRAMEBUFFER_BINDING`; macOS resolves GL after GTK’s `GLArea` realizes using `dlsym(RTLD_DEFAULT, …)` (same `RenderParam::FlipY` path as Linux). Engine props used here: `time-pos`, `duration`, `pause`, `eof-reached`, `path`, `video-timing-offset`, `save-position-on-quit`, `watch-later-dir`, `write-filename-in-watch-later-config`.
- mpv defaults are kept (`video-timing-offset` ≈ 0.05). **`mpv_render_context_report_swap`** is gated (**`SeqCst`**) with **`video-sync=display-resample`**: **Linux** and **macOS** use **`display-resample`** + swaps for plain **`vo=libmpv`** (**`restore_non_smooth_present_opts`**) and for Smooth **`vf`**; the gate is **off** only when **`restore`** falls back to **`audio`**. **`vf clr`** never disables swap reporting before **`video-sync`** leaves **`display-resample`**.
- **Local packet buffer:** main-player init in **`mpv_init_options`** (`src/mpv_embed/main_bundle_egl_render.rs`) turns the packet cache on and caps it at **`CACHE_SECS`**, with **`DEMUX_MAX_BYTES`** as the byte ceiling and the same seconds as demuxer readahead. That replaces the local-file default of about one second of readahead, which underruns when a slow or idle disk takes longer than that cushion (see [41](41-playback-stall-log.md)). The seconds cap also stops a paused warm preload from filling the whole byte ceiling. Seek-preview, thumbnail, and DVD probe players keep their tiny demuxer caps.
- **macOS native layer:** **`sync_layer_frame_now`** sizes **`RhinoMpvGlLayer`** to the **`NSWindow` `contentView` layer bounds** (the gdk-macos compositing root, which is geometry-flipped) — not the GTK **`GLArea`** allocation — so the video fills the player content area under opaque chrome. The **`GLArea`** remains the transparent hit-target / visibility sizer; overlay hide still follows the continue-grid widget. **`connect_notify_local`** on **`width`** / **`height`** plus GTK ticks (keyed on content-view size) keep the layer aligned during live resize and chrome reflow; after each geometry commit **`DriverStateHandle::mark_pending`** nudges **`CVDisplayLink`** so **`mpv_render_context_render`** runs at the new viewport instead of stretching an old frame until the next decoded sample. **`vf clr`** from **`apply_mpv_video`** brackets **`DriverStateHandle::begin_vf_teardown`** / **`end_vf_teardown`** so **`display_now`** / CALayer **`mpv`** draws do not overlap vapoursynth teardown (Smooth **off** mid-play). Failures that skip a sync log **`[rhino] video-layer:`** on plain **`cargo run`**.
- **macOS render thread:** **`RhinoMpvGlLayer`** is **not** `asynchronous` — that mode makes Core Animation call **`drawInCGLContext:`** on the main run loop, so any GTK main-thread stall (seek-preview load, thumbnails, layout) starved **`mpv_render_context_render`**, mpv logged *"not being called or stuck"* and dropped frames. **`display_now`** instead calls **`display`** on the **`CVDisplayLink`** thread inside an explicit **`CATransaction`**; the layer's **`draw_cb`** mutex serializes it with rare main-thread draws (bounds change). **`CVDisplayLinkStop`** waits for an in-flight callback, so **`with_vf_teardown`** still never overlaps a render.
- **macOS GL gate:** The transparent video **`GLArea`** still creates a gdk-macos GL context (alpha-0 clear). That context and the native **`CAOpenGLLayer`** CGL context both flush through **`AppleMetalOpenGLRenderer`**; overlapping **`make_current`/`glFlush`** has crashed in **`GLRResourceList::addFence`**. Owner: **`macos_gl_gate`** — **`make_current`** for every GTK GLArea path that can overlap video, **`bind_widget_paint`** for GDK snapshot **`make_current`** (nested `before-paint` / `after-paint` so an inner frame cannot drop an outer hold), **`enter`** inside layer **`display`**. The CVDisplayLink callback uses **`try_enter`** and skips the frame when GTK holds the gate (`CVDisplayLinkStop` waits for the callback). Paint binding is installed before the display link starts, and retries on **`map`** / idle when the frame clock is not ready yet — a miss logs **`[rhino] video-layer: GL gate has no frame clock`**. Preview **`create-context`** holds the gate across GTK's own context realize. Linux uses a no-op stub so call sites stay cfg-free.
- Audio output: `ao=pulse` on Linux (PipeWire’s Pulse compat works on typical GNOME systems); `ao=coreaudio` on macOS.
- Wakeup callback installed via `mpv_set_wakeup_callback`; consumer calls `wait_event(0)` until empty.
- Transport samples position about once per second (`transport_tick`). Seek-thumb updates stay off while the bottom bar is hidden (avoids invalidating animating chrome). When bars show again, `apply_chrome` nudges a tick so thumb and elapsed time match immediately.
- Observer setup seeds Play / sibling-nav / seek range from `mpv.get_property` immediately on first install so warm-preload finishes do not leave stale UI.
