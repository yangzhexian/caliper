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
use gpui_kit::base::{Root, RootPlugin};
use gpui_kit::component::TitleBar;
use gpui_kit::*;
use std::path::PathBuf;
use std::sync::Arc;

/// Presentation-layer root plugin that applies tabular numerals (`tnum`) and clean Windows
/// CJK/Latin font fallbacks across every window so live counters, scores, and deltas never jitter.
struct CaliperSurface;

impl Render for CaliperSurface {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl RootPlugin for CaliperSurface {
    fn style(&self, surface: &mut Stateful<Div>, _window: &mut Window, _cx: &mut App) {
        let text = surface.text_style();
        text.font_features = Some(FontFeatures(Arc::new(vec![("tnum".into(), 1)])));
        text.font_fallbacks = Some(FontFallbacks::from_fonts(vec![
            "Microsoft YaHei UI".into(),
            "Segoe UI".into(),
        ]));
    }
}

/// Parses desktop command line flags: `--smoke-compare`, `--no-auto-elevate`,
/// `--data-dir <path>` / `--data-dir=<path>`.
fn parse_launch_options(args: &[String]) -> LaunchOptions {
    let mut opts = LaunchOptions::default();
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--smoke-compare" {
            opts.smoke_compare = true;
        } else if arg == caliper_telemetry::NO_AUTO_ELEVATE_FLAG {
            opts.no_auto_elevate = true;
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

/// Checks whether persisted user preference requests opt-in UAC elevation on startup.
fn should_auto_elevate(launch: &LaunchOptions) -> bool {
    if launch.smoke_compare || launch.no_auto_elevate || caliper_telemetry::is_process_elevated() {
        return false;
    }
    let resolution = caliper_core::resolve_data_dir(launch.data_dir.clone());
    caliper_core::load_app_config(&resolution.path)
        .map(|cfg| cfg.run_as_admin)
        .unwrap_or(false)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let launch = parse_launch_options(&args);
    if should_auto_elevate(&launch) {
        let relaunch = caliper_telemetry::build_relaunch_args(launch.data_dir.as_deref());
        if caliper_telemetry::relaunch_as_administrator(&relaunch).is_ok() {
            return;
        }
    }
    let smoke_compare = launch.smoke_compare;

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            Root::register_plugin(cx, |_, _| CaliperSurface);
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
    use super::{parse_launch_options, should_auto_elevate};
    use std::path::PathBuf;

    fn args(raw: &[&str]) -> Vec<String> {
        raw.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn parses_data_dir_smoke_and_no_auto_elevate_flags() {
        let opts = parse_launch_options(&args(&[
            "--smoke-compare",
            "--no-auto-elevate",
            "--data-dir",
            "D:\\bench",
        ]));
        assert!(opts.smoke_compare);
        assert!(opts.no_auto_elevate);
        assert_eq!(opts.data_dir, Some(PathBuf::from("D:\\bench")));

        let eq = parse_launch_options(&args(&["--data-dir=E:\\x"]));
        assert_eq!(eq.data_dir, Some(PathBuf::from("E:\\x")));
        assert!(!eq.smoke_compare);
        assert!(!eq.no_auto_elevate);

        let missing = parse_launch_options(&args(&["--data-dir"]));
        assert_eq!(missing.data_dir, None);
        let blank = parse_launch_options(&args(&["--data-dir", "  "]));
        assert_eq!(blank.data_dir, None);
    }

    #[test]
    fn auto_elevate_respects_smoke_loop_guard_and_default_false() {
        let smoke = parse_launch_options(&args(&["--smoke-compare"]));
        assert!(!should_auto_elevate(&smoke));

        let guarded = parse_launch_options(&args(&["--no-auto-elevate"]));
        assert!(!should_auto_elevate(&guarded));
    }
}
