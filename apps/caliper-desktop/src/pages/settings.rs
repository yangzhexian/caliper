use crate::app::{CaliperApp, NoticeTone};
use crate::ui::{Lang, SegmentItem, caption, card, divider, page, page_header, segmented, t, tf};
use caliper_core::{DataDirSource, LanguagePreference, ThemePreference, app_config_path};
use caliper_telemetry::PawnIoStatus;
use caliper_view_logic::language_native_name;
use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{IconName, *};
use gpui_kit::*;

const THEMES: [ThemePreference; 3] = [
    ThemePreference::System,
    ThemePreference::Dark,
    ThemePreference::Light,
];
const LANGUAGES: [LanguagePreference; 3] = [
    LanguagePreference::System,
    LanguagePreference::ZhCn,
    LanguagePreference::En,
];
const ITERATIONS: [usize; 3] = [1, 3, 5];

pub fn render(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let mut col = page()
        .child(page_header(t(lang, "Settings"), None, cx))
        .child(render_appearance(app, cx))
        .child(render_policy(app, cx))
        .child(render_permissions(app, cx))
        .child(render_sources(app, cx))
        .child(render_data_dir(app, cx));
    if let Some(ref notice) = app.settings_notice {
        let theme = cx.theme();
        let color = match notice.tone {
            NoticeTone::Error => theme.danger,
            NoticeTone::Warning => theme.warning,
            NoticeTone::Success => theme.success,
            NoticeTone::Info => theme.muted_foreground,
        };
        col = col.child(div().text_xs().text_color(color).child(notice.render(lang)));
    }
    col
}

/// Label (+ optional helper) on the left, control on the right.
fn setting_row(
    label: &'static str,
    helper: Option<String>,
    control: impl IntoElement,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let hover_bg = theme.muted.opacity(0.32);
    let mut text = div()
        .v_flex()
        .flex_1()
        .min_w_0()
        .gap_0p5()
        .child(div().text_sm().text_color(theme.foreground).child(label));
    if let Some(helper) = helper {
        text = text.child(caption(helper, cx));
    }
    div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_6()
        .min_h(px(36.0))
        .px_2()
        .mx(px(-8.0))
        .rounded_md()
        .hover(move |s| s.bg(hover_bg))
        .child(text)
        .child(div().flex_none().child(control))
}

fn theme_label(lang: Lang, pref: ThemePreference) -> &'static str {
    match pref {
        ThemePreference::System => t(lang, "Follow System"),
        ThemePreference::Dark => t(lang, "Dark"),
        ThemePreference::Light => t(lang, "Light"),
    }
}

fn render_appearance(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let theme_items = THEMES
        .iter()
        .map(|p| SegmentItem::new(theme_label(lang, *p), app.config.theme == *p))
        .collect();
    let theme_ctl = segmented(
        "settings-theme",
        theme_items,
        |this: &mut CaliperApp, idx, window, cx| this.set_theme_preference(THEMES[idx], window, cx),
        cx,
    );
    let lang_items = LANGUAGES
        .iter()
        .map(|p| SegmentItem::new(language_native_name(*p, lang), app.config.language == *p))
        .collect();
    let lang_ctl = segmented(
        "settings-language",
        lang_items,
        |this: &mut CaliperApp, idx, window, cx| {
            this.set_language_preference(LANGUAGES[idx], window, cx)
        },
        cx,
    );

    card(cx)
        .gap_2()
        .child(caption(t(lang, "Appearance"), cx))
        .child(setting_row(t(lang, "Theme"), None, theme_ctl, cx))
        .child(divider(cx))
        .child(setting_row(
            t(lang, "Language"),
            Some(t(lang, "Applies immediately.").to_string()),
            lang_ctl,
            cx,
        ))
}

fn render_policy(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let iter_items = ITERATIONS
        .iter()
        .map(|n| SegmentItem::new(tf(lang, "{0}×", &[n]), app.config.default_iterations == *n))
        .collect();
    let iter_ctl = segmented(
        "settings-iterations",
        iter_items,
        |this: &mut CaliperApp, idx, _, cx| this.set_default_iterations(ITERATIONS[idx], cx),
        cx,
    );

    card(cx)
        .gap_2()
        .child(caption(t(lang, "Benchmark policy"), cx))
        .child(setting_row(
            t(lang, "Iterations per test"),
            None,
            iter_ctl,
            cx,
        ))
        .child(divider(cx))
        .child(setting_row(
            t(lang, "Cooldown between tests (ms)"),
            None,
            div()
                .w(px(140.0))
                .child(Input::new(&app.cooldown_input).small()),
            cx,
        ))
        .child(divider(cx))
        .child(setting_row(
            t(lang, "Quick mode by default"),
            Some(t(lang, "1 iteration, no cooldown").to_string()),
            Switch::new("settings-quick-switch")
                .small()
                .checked(app.config.quick_mode)
                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                    this.set_default_quick_mode(*checked, cx);
                })),
            cx,
        ))
        .child(divider(cx))
        .child(setting_row(
            t(lang, "Live telemetry by default"),
            None,
            Switch::new("settings-telemetry-switch")
                .small()
                .checked(app.config.enable_telemetry)
                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                    this.set_default_telemetry(*checked, cx);
                })),
            cx,
        ))
}

fn render_permissions(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let is_elevated = app.is_elevated;
    let is_running = app.is_running;
    let elevation_busy = app.elevation_busy;
    let run_as_admin = app.config.run_as_admin;
    let pawnio_status = app.pawnio_status;
    let elevation_notice = app.elevation_notice.clone();

    let elevate_btn = (!is_elevated).then(|| {
        Button::new("settings-restart-admin-btn")
            .outline()
            .small()
            .loading(elevation_busy)
            .disabled(is_running || elevation_busy)
            .label(t(lang, "Restart as administrator"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.restart_as_administrator(cx);
            }))
    });

    let admin_switch = Switch::new("settings-admin-switch")
        .small()
        .disabled(is_running || elevation_busy)
        .checked(run_as_admin)
        .on_click(cx.listener(|this, checked: &bool, _, cx| {
            this.set_run_as_admin(*checked, cx);
        }));

    let refresh_pawnio_btn = Button::new("settings-refresh-pawnio-btn")
        .ghost()
        .small()
        .label(t(lang, "Refresh"))
        .on_click(cx.listener(|this, _, _, cx| {
            this.refresh_pawnio_status(cx);
        }));

    let download_pawnio_btn = matches!(
        pawnio_status,
        PawnIoStatus::NotInstalled | PawnIoStatus::ServiceStopped
    )
    .then(|| {
        Button::new("settings-download-pawnio-btn")
            .outline()
            .small()
            .label(t(lang, "Download PawnIO"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.open_pawnio_download(cx);
            }))
    });

    let theme = cx.theme();
    let (badge_label, badge_fg, badge_bg, helper_text) = if is_elevated {
        (
            t(lang, "Administrator"),
            theme.success,
            theme.success.opacity(0.14),
            t(
                lang,
                "Administrator access active. Hardware thermal sensors (ACPI, HWiNFO Shared Memory, LibreHardwareMonitor) are enabled.",
            ),
        )
    } else {
        (
            t(lang, "Standard user"),
            theme.muted_foreground,
            theme.muted.opacity(0.5),
            t(
                lang,
                "Running as standard user. Elevate to unlock ACPI and shared-memory CPU temperature sensors.",
            ),
        )
    };

    let status_badge = div()
        .px_2()
        .py_0p5()
        .rounded(px(6.0))
        .bg(badge_bg)
        .text_xs()
        .font_medium()
        .text_color(badge_fg)
        .child(badge_label);

    let mut priv_controls = div().h_flex().items_center().gap_2().child(status_badge);
    if let Some(btn) = elevate_btn {
        priv_controls = priv_controls.child(btn);
    }

    let (pawnio_badge_text, pawnio_fg, pawnio_bg, pawnio_helper) = match pawnio_status {
        PawnIoStatus::Ready {
            major,
            minor,
            patch,
        } => (
            tf(
                lang,
                "PawnIO v{0}.{1}.{2} active",
                &[&major, &minor, &patch],
            ),
            theme.success,
            theme.success.opacity(0.14),
            t(
                lang,
                "Direct CPU temperature, package power, and CCD delta sensors are active.",
            ),
        ),
        PawnIoStatus::NeedsAdmin => (
            t(lang, "Installed (needs admin)").to_string(),
            theme.info,
            theme.info.opacity(0.14),
            t(
                lang,
                "PawnIO driver is installed. Elevate as administrator to read live CPU temperatures.",
            ),
        ),
        PawnIoStatus::ServiceStopped => (
            t(lang, "Driver stopped").to_string(),
            theme.warning,
            theme.warning.opacity(0.14),
            t(
                lang,
                "PawnIO service is registered but not running. Repair or reinstall PawnIO to enable direct sensors.",
            ),
        ),
        PawnIoStatus::NotInstalled | PawnIoStatus::Unsupported => (
            t(lang, "Not installed").to_string(),
            theme.muted_foreground,
            theme.muted.opacity(0.5),
            t(
                lang,
                "Install the official signed PawnIO driver (same as Argus) to read CPU temperatures directly.",
            ),
        ),
    };

    let pawnio_badge = div()
        .px_2()
        .py_0p5()
        .rounded(px(6.0))
        .bg(pawnio_bg)
        .text_xs()
        .font_medium()
        .text_color(pawnio_fg)
        .child(pawnio_badge_text);

    let mut pawnio_controls = div()
        .h_flex()
        .items_center()
        .gap_2()
        .child(pawnio_badge)
        .child(refresh_pawnio_btn);
    if let Some(btn) = download_pawnio_btn {
        pawnio_controls = pawnio_controls.child(btn);
    }

    let mut body = card(cx)
        .gap_2()
        .child(caption(t(lang, "Permissions"), cx))
        .child(setting_row(
            t(lang, "Privilege level"),
            Some(helper_text.to_string()),
            priv_controls,
            cx,
        ))
        .child(divider(cx))
        .child(setting_row(
            t(lang, "Run as administrator"),
            Some(
                t(
                    lang,
                    "Triggers Windows UAC immediately and keeps administrator elevation on startup.",
                )
                .to_string(),
            ),
            admin_switch,
            cx,
        ))
        .child(divider(cx))
        .child(setting_row(
            t(lang, "Kernel sensor driver (PawnIO)"),
            Some(pawnio_helper.to_string()),
            pawnio_controls,
            cx,
        ));

    if let Some(ref notice) = elevation_notice {
        let color = match notice.tone {
            NoticeTone::Error => theme.danger,
            NoticeTone::Warning => theme.warning,
            NoticeTone::Success => theme.success,
            NoticeTone::Info => theme.muted_foreground,
        };
        body = body
            .child(divider(cx))
            .child(div().text_xs().text_color(color).child(notice.render(lang)));
    }

    body
}

fn render_sources(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let input_row = |label: &'static str, entity: &Entity<_>, cx: &App| {
        setting_row(
            label,
            None,
            div().w(px(320.0)).child(Input::new(entity).small()),
            cx,
        )
    };

    card(cx)
        .gap_2()
        .child(caption(t(lang, "Data sources"), cx))
        .child(input_row(
            t(lang, "Storage test scratch folder"),
            &app.storage_dir_input,
            cx,
        ))
        .child(divider(cx))
        .child(input_row(
            t(lang, "GPU adapter filter"),
            &app.gpu_filter_input,
            cx,
        ))
        .child(divider(cx))
        .child(input_row(
            t(lang, "Argus history folder"),
            &app.argus_dir_input,
            cx,
        ))
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_end()
                .gap_2()
                .pt_2()
                .child(
                    Button::new("settings-reset-btn")
                        .ghost()
                        .small()
                        .label(t(lang, "Restore defaults"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.reset_default_settings(window, cx);
                        })),
                )
                .child(
                    Button::new("settings-save-btn")
                        .primary()
                        .small()
                        .label(t(lang, "Save"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.save_settings_from_inputs(cx);
                        })),
                ),
        )
}

fn data_dir_source_text(lang: Lang, source: DataDirSource) -> &'static str {
    match source {
        DataDirSource::CommandLine => t(lang, "Set by the --data-dir launch option."),
        DataDirSource::Environment => t(lang, "Set by the CALIPER_DATA_DIR environment variable."),
        DataDirSource::Workspace => t(
            lang,
            "Development build: shared data folder in the workspace.",
        ),
        DataDirSource::Portable => t(lang, "Portable: stored next to the application."),
        DataDirSource::LocalAppData => t(
            lang,
            "The application folder is read-only, so the user profile folder is used.",
        ),
        DataDirSource::Temp => t(
            lang,
            "No writable folder was found, so the temporary folder is used.",
        ),
    }
}

fn render_data_dir(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let theme = cx.theme();
    let cfg_path = app_config_path(&app.data_dir);

    let mut body = card(cx)
        .gap_2()
        .child(caption(t(lang, "Local data"), cx))
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap_4()
                .child(
                    div()
                        .v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme.foreground)
                                .child(app.data_dir.display().to_string()),
                        )
                        .child(caption(data_dir_source_text(lang, app.data_dir_source), cx))
                        .child(caption(
                            tf(lang, "Config file: {0}", &[&cfg_path.display()]),
                            cx,
                        )),
                )
                .child(
                    Button::new("settings-open-data-dir")
                        .outline()
                        .small()
                        .icon(IconName::FolderOpen)
                        .label(t(lang, "Open folder"))
                        .on_click(cx.listener(|this, _, _, cx| this.open_data_dir(cx))),
                ),
        );

    if app.legacy_batch_count > 0
        && let Some(ref legacy) = app.legacy_dir
    {
        body = body.child(divider(cx)).child(setting_row(
            t(lang, "Previous data folder"),
            Some(tf(
                lang,
                "{0} batches found in {1}. Importing copies them; nothing is deleted.",
                &[&app.legacy_batch_count, &legacy.display()],
            )),
            Button::new("settings-import-legacy")
                .outline()
                .small()
                .label(t(lang, "Import"))
                .on_click(cx.listener(|this, _, _, cx| this.import_legacy_data(cx))),
            cx,
        ));
    }
    body
}
