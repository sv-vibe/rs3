//! The window's own top bar, in place of the system's: what moves the window, and its buttons.
use crate::theme::TOPBAR_HEIGHT;
use gpui_kit::{
    component::{TITLE_BAR_HEIGHT, TitleBar, window_paddings},
    prelude::FluentBuilder as _,
    *,
};
use std::cell::Cell;

pub fn options() -> WindowOptions {
    WindowOptions { window_decorations: Some(WindowDecorations::Client), ..TitleBar::window_options() }
}

/// False when the desktop insists on its own frame, or the window has none.
fn is_ours(window: &Window) -> bool {
    !window.is_fullscreen() && (cfg!(windows) || matches!(window.window_decorations(), Decorations::Client { .. }))
}

/// The part of the window the app fills. On Linux its shadow and border belong to the window too.
pub fn area(window: &Window) -> Bounds<Pixels> {
    let mut around = window_paddings(window);
    if let Decorations::Client { tiling } = window.window_decorations() {
        let line = |is_tiled: bool| if is_tiled { px(0.) } else { px(1.) };
        around.top += line(tiling.top);
        around.left += line(tiling.left);
        around.right += line(tiling.right);
        around.bottom += line(tiling.bottom);
    }
    let whole = window.viewport_size();
    Bounds::new(point(around.left, around.top), size(whole.width - around.left - around.right, whole.height - around.top - around.bottom))
}

pub fn room(window: &Window) -> Size<Pixels> {
    area(window).size
}

/// The width the window's buttons take from the bar at the top right.
pub fn controls_width(window: &Window, #[cfg_attr(windows, allow(unused_variables))] cx: &App) -> Pixels {
    if !is_ours(window) {
        return px(0.);
    }
    #[cfg(windows)]
    let count = 3;
    #[cfg(not(windows))]
    let count = {
        let can = window.window_controls();
        let layout = cx.button_layout().unwrap_or_else(WindowButtonLayout::linux_default);
        let shown = |button: &WindowButton| match button {
            WindowButton::Minimize => can.minimize,
            WindowButton::Maximize => can.maximize,
            WindowButton::Close => true,
        };
        layout.left.iter().chain(&layout.right).flatten().filter(|button| shown(button)).count()
    };
    TITLE_BAR_HEIGHT * count as f32
}

/// The height at the top that the window's buttons need for themselves.
pub fn controls_height(window: &Window) -> f32 {
    if is_ours(window) { TOPBAR_HEIGHT } else { 0. }
}

thread_local! {
    /// The button went down on empty space of a top bar, and the pointer has not moved since.
    static IS_HELD: Cell<bool> = const { Cell::new(false) };
}

/// Lies under the content of a top bar, so that the bar's empty space moves the window.
///
/// The kit's own bar also answers a double click on a button in it, by maximizing.
pub fn handle(window: &Window) -> Option<impl IntoElement + use<>> {
    let handle = div().id("window-handle").absolute().inset_0().window_control_area(WindowControlArea::Drag);
    is_ours(window).then(|| {
        // Windows does all of this itself from the area.
        handle.when(cfg!(target_os = "linux"), |handle| {
            handle
                .on_mouse_down(MouseButton::Left, |event, window, _| {
                    let is_empty = !window.default_prevented();
                    IS_HELD.set(is_empty && event.click_count == 1);
                    if is_empty && event.click_count == 2 {
                        window.zoom_window();
                    }
                })
                .on_mouse_down(MouseButton::Right, |event, window, _| {
                    if !window.default_prevented() {
                        window.show_window_menu(event.position);
                    }
                })
                .on_mouse_up(MouseButton::Left, |_, _, _| IS_HELD.set(false))
                .on_mouse_up_out(MouseButton::Left, |_, _, _| IS_HELD.set(false))
                .on_mouse_move(|event, window, cx| {
                    if event.pressed_button == Some(MouseButton::Left) && IS_HELD.take() {
                        cx.stop_active_drag(window);
                        window.start_window_move();
                    }
                })
        })
    })
}

/// Something to press in a top bar. It keeps the handle below from taking the press, which on Windows
/// would never reach it.
pub fn control(child: impl IntoElement) -> Div {
    div().flex().flex_none().occlude().child(child)
}

/// The window's buttons, at the top right over everything the app draws.
pub fn controls<F: Fn(&ClickEvent, &mut Window, &mut App) + 'static>(window: &Window, on_close: F) -> Option<impl IntoElement + use<F>> {
    // Windows asks the areas from the bottom up, so the bar below must not be one of them here.
    let buttons = is_ours(window).then(|| div().absolute().top_0().right_0().occlude().child(TitleBar::new().h(px(TOPBAR_HEIGHT)).p_0().bg(transparent_black()).border_b_0().on_close_window(on_close)))?;
    Some(deferred(buttons).with_priority(2))
}
