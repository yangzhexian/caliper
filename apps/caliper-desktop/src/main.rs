#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

extern crate gpui_kit as gpui;

mod app;
mod charts;
mod components;
mod pages;
mod runner;

use app::CaliperApp;
use gpui_kit::*;

fn main() {
    let smoke_compare = std::env::args().any(|arg| arg == "--smoke-compare");
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Caliper — Hardware Benchmark & Tuning Suite".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let (_, app_entity) = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| CaliperApp::new(window, cx))
            })
            .expect("failed to open Caliper window");
            if smoke_compare {
                app_entity.update(cx, |app, cx| app.start_smoke_compare_walkthrough(cx));
            }
        });
}
