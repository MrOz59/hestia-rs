#![cfg(debug_assertions)]

use hestia_app::AppWindow;
use hestia_core::StatsPosition;
use i_slint_backend_testing::ElementHandle;
use slint::{ComponentHandle, LogicalSize};

#[test]
fn statistics_overlay_anchors_and_clears_the_menu() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.set_is_android(true);
    ui.set_starting(false);
    ui.set_screen(4);
    ui.set_stream_show_stats(true);
    ui.set_stream_show_menu_button(false);
    ui.set_stream_stats("90 fps\n37.5 Mbps\nRTT 5 ms".into());
    ui.show().unwrap();

    let overlay = || {
        ElementHandle::find_by_element_id(&ui, "StreamView::stats-overlay")
            .next()
            .unwrap()
    };

    for viewport in [LogicalSize::new(1280.0, 720.0), LogicalSize::new(360.0, 720.0)] {
        ui.window().set_size(viewport);
        for (index, _) in StatsPosition::ALL.iter().enumerate() {
            ui.set_stream_stats_position(index as i32);
            slint::platform::update_timers_and_animations();
            let panel = overlay();
            let size = panel.size();
            let position = panel.absolute_position();
            let horizontal = [
                12.0,
                (viewport.width - size.width) / 2.0,
                viewport.width - size.width - 12.0,
            ];
            let vertical = [
                12.0,
                (viewport.height - size.height) / 2.0,
                viewport.height - size.height - 12.0,
            ];
            assert!((position.x - horizontal[index % 3]).abs() < 1.0);
            assert!((position.y - vertical[index / 3]).abs() < 1.0);
            assert!(size.width < viewport.width / 2.0);
            assert!(size.height > 40.0);
        }
    }

    ui.set_stream_stats_position(2);
    ui.set_stream_show_menu_button(true);
    slint::platform::update_timers_and_animations();
    let menu = ElementHandle::find_by_element_id(&ui, "StreamView::menu-button")
        .next()
        .unwrap();
    assert!(overlay().absolute_position().y > menu.absolute_position().y + menu.size().height);
}
