#![cfg_attr(all(not(debug_assertions), not(test)), windows_subsystem = "windows")]

extern crate gpui_kit as gpui;

mod app;
mod charts;
mod components;
#[cfg(test)]
mod i18n_coverage;
mod pages;
mod runner;
mod ui;

use app::{CaliperApp, LaunchOptions};
use gpui_kit::component::TitleBar;
use gpui_kit::*;
use std::path::PathBuf;

/// Parses desktop command line flags: `--smoke-compare`, `--data-dir <path>` / `--data-dir=<path>`.
fn parse_launch_options(args: &[String]) -> LaunchOptions {
    let mut opts = LaunchOptions::default();
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--smoke-compare" {
            opts.smoke_compare = true;
        } else if arg == "--data-dir" {
            if let Some(val) = args.get(i + 1).filter(|v| !v.trim().is_empty()) {
                opts.data_dir = Some(PathBuf::from(val.trim()));
                i += 1;
            }
        } else if let Some(val) = arg.strip_prefix("--data-dir=")
            && !val.trim().is_empty()
        {
            opts.data_dir = Some(PathBuf::from(val.trim()));
        }
        i += 1;
    }
    opts
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let launch = parse_launch_options(&args);
    let smoke_compare = launch.smoke_compare;

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
            let base = TitleBar::window_options();
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(960.0), px(640.0))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Caliper".into()),
                    ..TitleBar::title_bar_options()
                }),
                ..base
            };
            let launch = launch.clone();
            let (_, app_entity) = gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| CaliperApp::new(launch, window, cx))
            })
            .expect("failed to open Caliper window");
            if smoke_compare {
                app_entity.update(cx, |app, cx| app.start_smoke_compare_walkthrough(cx));
            }
        });
}

#[cfg(test)]
mod tests {
    use super::parse_launch_options;
    use std::path::PathBuf;

    fn args(raw: &[&str]) -> Vec<String> {
        raw.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn parses_data_dir_and_smoke_flags() {
        let opts = parse_launch_options(&args(&["--smoke-compare", "--data-dir", "D:\\bench"]));
        assert!(opts.smoke_compare);
        assert_eq!(opts.data_dir, Some(PathBuf::from("D:\\bench")));

        let eq = parse_launch_options(&args(&["--data-dir=E:\\x"]));
        assert_eq!(eq.data_dir, Some(PathBuf::from("E:\\x")));
        assert!(!eq.smoke_compare);

        let missing = parse_launch_options(&args(&["--data-dir"]));
        assert_eq!(missing.data_dir, None);
        let blank = parse_launch_options(&args(&["--data-dir", "  "]));
        assert_eq!(blank.data_dir, None);
    }
}
