use crate::app::CaliperApp;
use crate::pages::{page_header, section_title, surface_card};
use caliper_core::{ThemePreference, app_config_path};
use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::label::Label;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::*;
use gpui_kit::*;

pub fn render(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    div()
        .v_flex()
        .w_full()
        .p_6()
        .gap_5()
        .child(page_header(
            "Settings",
            "Configure theme preference, benchmark execution policy, and telemetry data sources.",
            cx,
        ))
        .child(render_appearance_card(app, cx))
        .child(render_execution_policy_card(app, cx))
        .child(render_paths_and_sources_card(app, cx))
        .child(render_data_location_card(app, cx))
}

fn render_appearance_card(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let options = [
        ("theme-system", ThemePreference::System),
        ("theme-dark", ThemePreference::Dark),
        ("theme-light", ThemePreference::Light),
    ];

    let mut row = div().h_flex().gap_2();
    for (id, pref) in options {
        let active = app.config.theme == pref;
        let mut btn = Button::new(id).small().label(pref.display_name());
        if active {
            btn = btn.primary();
        } else {
            btn = btn.outline();
        }
        row = row.child(btn.on_click(cx.listener(move |this, _, window, cx| {
            this.set_theme_preference(pref, window, cx);
        })));
    }

    surface_card(cx)
        .child(section_title("Appearance", cx))
        .child(
            Label::new("Theme changes apply immediately and persist to config.json.")
                .text_xs()
                .text_color(cx.theme().muted_foreground),
        )
        .child(row)
}

fn render_execution_policy_card(
    app: &CaliperApp,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let theme = cx.theme();
    let iter_choices = [1_usize, 3, 5];
    let mut iter_btns = div().h_flex().gap_2();
    for count in iter_choices {
        let active = app.config.default_iterations == count;
        let mut btn = Button::new(("iter-choice", count))
            .small()
            .label(format!("{count}x"));
        if active {
            btn = btn.primary();
        } else {
            btn = btn.outline();
        }
        iter_btns = iter_btns.child(btn.on_click(cx.listener(move |this, _, _, cx| {
            this.set_default_iterations(count, cx);
        })));
    }

    surface_card(cx)
        .child(section_title("Benchmark Execution Policy", cx))
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_6()
                .flex_wrap()
                .child(
                    div()
                        .v_flex()
                        .gap_1()
                        .child(
                            Label::new("Default Iterations")
                                .text_xs()
                                .text_color(theme.muted_foreground),
                        )
                        .child(iter_btns),
                )
                .child(
                    div()
                        .v_flex()
                        .w(px(180.0))
                        .gap_1()
                        .child(
                            Label::new("Cooldown Between Workloads (ms)")
                                .text_xs()
                                .text_color(theme.muted_foreground),
                        )
                        .child(Input::new(&app.cooldown_input).small()),
                ),
        )
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_6()
                .flex_wrap()
                .pt_1()
                .child(
                    Switch::new("settings-quick-switch")
                        .small()
                        .checked(app.config.quick_mode)
                        .label("Default to Quick Mode")
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.set_default_quick_mode(*checked, cx);
                        })),
                )
                .child(
                    Switch::new("settings-telemetry-switch")
                        .small()
                        .checked(app.config.enable_telemetry)
                        .label("Enable Live Telemetry by Default")
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.set_default_telemetry(*checked, cx);
                        })),
                ),
        )
}

fn render_paths_and_sources_card(
    app: &CaliperApp,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let theme = cx.theme();
    let mut card = surface_card(cx)
        .child(section_title("Hardware & Telemetry Sources", cx))
        .child(
            div()
                .v_flex()
                .gap_1()
                .child(
                    Label::new("Storage Scratch Directory (--storage-dir)")
                        .text_xs()
                        .text_color(theme.muted_foreground),
                )
                .child(Input::new(&app.storage_dir_input).small()),
        )
        .child(
            div()
                .v_flex()
                .gap_1()
                .child(
                    Label::new("GPU Adapter Filter Keyword")
                        .text_xs()
                        .text_color(theme.muted_foreground),
                )
                .child(Input::new(&app.gpu_filter_input).small()),
        )
        .child(
            div()
                .v_flex()
                .gap_1()
                .child(
                    Label::new("Argus .hist Telemetry Directory")
                        .text_xs()
                        .text_color(theme.muted_foreground),
                )
                .child(Input::new(&app.argus_dir_input).small()),
        )
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_3()
                .pt_2()
                .child(
                    Button::new("settings-save-btn")
                        .primary()
                        .small()
                        .label("Save Settings")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.save_settings_from_inputs(cx);
                        })),
                )
                .child(
                    Button::new("settings-reset-btn")
                        .outline()
                        .small()
                        .label("Reset Defaults")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.reset_default_settings(window, cx);
                        })),
                ),
        );

    if let Some(ref notice) = app.settings_notice {
        card = card.child(
            Label::new(notice.clone())
                .text_xs()
                .text_color(theme.success),
        );
    }

    card
}

fn render_data_location_card(app: &CaliperApp, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let cfg_path = app_config_path(&app.data_dir);
    let batches_path = app.data_dir.join("batches");

    surface_card(cx)
        .child(section_title("Local Data Directory", cx))
        .child(
            Label::new(format!("Config file: {}", cfg_path.display()))
                .text_xs()
                .text_color(theme.muted_foreground),
        )
        .child(
            Label::new(format!("Batch store: {}", batches_path.display()))
                .text_xs()
                .text_color(theme.muted_foreground),
        )
}
