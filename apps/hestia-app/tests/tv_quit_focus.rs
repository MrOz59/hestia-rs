#![cfg(debug_assertions)]

use std::{cell::Cell, rc::Rc, time::Duration};

use hestia_app::{AppCard, AppWindow};
use slint::platform::{Key, WindowEvent};
use slint::{ComponentHandle, LogicalSize, Model, ModelRc, VecModel};

fn settle() {
    for delay in [20, 400] {
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(delay));
        slint::platform::update_timers_and_animations();
    }
}

fn press(ui: &AppWindow, key: Key) {
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: key.into() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    settle();
}

fn tv_window() -> AppWindow {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.set_is_android(true);
    ui.set_has_touch_input(false);
    ui.set_starting(false);
    ui.window().set_size(LogicalSize::new(3840.0, 2160.0));
    ui.show().unwrap();
    ui.window().dispatch_event(WindowEvent::WindowActiveChanged(true));
    ui
}

#[test]
fn dpad_can_open_an_app_after_quitting_the_running_app() {
    let ui = tv_window();
    let apps = Rc::new(VecModel::from(vec![
        AppCard {
            id: 1,
            title: "Desktop".into(),
            running: true,
            ..Default::default()
        },
        AppCard {
            id: 2,
            title: "Other app".into(),
            ..Default::default()
        },
    ]));
    ui.set_apps(ModelRc::from(apps.clone()));
    ui.set_app_running(true);
    ui.set_screen(4);
    settle();
    ui.set_screen(1);
    settle();

    let quit = Rc::new(Cell::new(false));
    let quit_called = quit.clone();
    ui.on_quit_app(move || quit_called.set(true));
    let launched = Rc::new(Cell::new(0));
    let last_launched = launched.clone();
    ui.on_launch_app(move |id| last_launched.set(id));

    // Focus Resume, move to Quit, then confirm Quit in the modal.
    for key in [
        Key::DownArrow,
        Key::RightArrow,
        Key::Return,
        Key::RightArrow,
        Key::Return,
    ] {
        press(&ui, key);
    }
    assert!(quit.get(), "fixture should have called Quit");
    assert_eq!(launched.get(), 0, "fixture should not have called Resume");

    // Model the asynchronous host refresh after Quit.
    ui.set_app_running(false);
    let mut desktop = apps.row_data(0).unwrap();
    desktop.running = false;
    apps.set_row_data(0, desktop);
    settle();

    press(&ui, Key::DownArrow);
    press(&ui, Key::Return);
    assert_eq!(launched.get(), 1, "the D-pad should reach the Desktop tile after Quit");
}
