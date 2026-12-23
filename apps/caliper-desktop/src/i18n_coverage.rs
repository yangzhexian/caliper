//! Guards the "no mixed-language UI" requirement (WP-404): every English source string passed to
//! `t(lang, "…")`, `tf(lang, "…")` or a `Notice::*("…")` constructor anywhere in the desktop app
//! must have a Simplified Chinese translation in `caliper_view_logic::i18n`.

use caliper_view_logic::has_zh_translation;

const SOURCES: &[(&str, &str)] = &[
    ("app.rs", include_str!("app.rs")),
    ("runner.rs", include_str!("runner.rs")),
    ("ui.rs", include_str!("ui.rs")),
    ("pages/run.rs", include_str!("pages/run.rs")),
    (
        "pages/run_dashboard.rs",
        include_str!("pages/run_dashboard.rs"),
    ),
    ("pages/compare.rs", include_str!("pages/compare.rs")),
    ("pages/batches.rs", include_str!("pages/batches.rs")),
    ("pages/settings.rs", include_str!("pages/settings.rs")),
    ("charts/mod.rs", include_str!("charts/mod.rs")),
    (
        "charts/compact_table.rs",
        include_str!("charts/compact_table.rs"),
    ),
    (
        "charts/live_stream.rs",
        include_str!("charts/live_stream.rs"),
    ),
    ("charts/multi_line.rs", include_str!("charts/multi_line.rs")),
    (
        "charts/thermal_view.rs",
        include_str!("charts/thermal_view.rs"),
    ),
    (
        "charts/efficiency_scatter.rs",
        include_str!("charts/efficiency_scatter.rs"),
    ),
    (
        "charts/capability_radar.rs",
        include_str!("charts/capability_radar.rs"),
    ),
    ("charts/views.rs", include_str!("charts/views.rs")),
    (
        "components/hardware_diff_drawer.rs",
        include_str!("components/hardware_diff_drawer.rs"),
    ),
    (
        "components/preset_editor_drawer.rs",
        include_str!("components/preset_editor_drawer.rs"),
    ),
    (
        "components/export_drawer.rs",
        include_str!("components/export_drawer.rs"),
    ),
];

fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

/// Reads a Rust string literal starting at the opening quote; returns (content, end index).
fn read_string_literal(src: &str, start: usize) -> Option<(String, usize)> {
    let bytes = src.as_bytes();
    if bytes.get(start) != Some(&b'"') {
        return None;
    }
    let mut out = String::new();
    let mut chars = src[start + 1..].char_indices();
    while let Some((off, ch)) = chars.next() {
        match ch {
            '"' => return Some((out, start + 1 + off + 1)),
            '\\' => match chars.next() {
                Some((_, 'n')) => out.push('\n'),
                Some((_, 't')) => out.push('\t'),
                Some((_, other)) => out.push(other),
                None => return None,
            },
            _ => out.push(ch),
        }
    }
    None
}

/// Extracts translation keys used with `t(lang, "...")`, `tf(lang, "...")`,
/// `t(self.lang, "...")` and `Notice::{info,success,warning,error}("...")`.
pub fn extract_keys(src: &str) -> Vec<String> {
    let bytes = src.as_bytes();
    let mut keys = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &src[i..];
        let prev_is_ident = i > 0 && {
            let p = bytes[i - 1];
            p.is_ascii_alphanumeric() || p == b'_' || p == b'.' || p == b':'
        };

        let mut cursor = None;
        if !prev_is_ident && (rest.starts_with("t(") || rest.starts_with("tf(")) {
            let open = i + rest.find('(').unwrap_or(0) + 1;
            let mut j = skip_ws(bytes, open);
            for lang_tok in ["self.lang", "lang"] {
                if src[j..].starts_with(lang_tok) {
                    j = skip_ws(bytes, j + lang_tok.len());
                    if bytes.get(j) == Some(&b',') {
                        cursor = Some(skip_ws(bytes, j + 1));
                    }
                    break;
                }
            }
        } else {
            for ctor in [
                "Notice::info(",
                "Notice::success(",
                "Notice::warning(",
                "Notice::error(",
                "failed(",
            ] {
                if rest.starts_with(ctor) {
                    cursor = Some(skip_ws(bytes, i + ctor.len()));
                    break;
                }
            }
        }

        if let Some(pos) = cursor
            && let Some((key, end)) = read_string_literal(src, pos)
        {
            keys.push(key);
            i = end;
            continue;
        }
        i += src[i..].chars().next().map_or(1, char::len_utf8);
    }
    keys
}

#[test]
fn extractor_handles_multiline_calls_and_notices() {
    let sample = r#"
        let a = t(lang, "Run");
        let b = tf(
            lang,
            "{0} tests",
            &[&n],
        );
        let c = t(self.lang, "Settings");
        let d = Notice::error("Could not save: {0}", vec![]);
        let e = format!("not(lang, \"x\")");
        let f = start(lang, "Ignored");
    "#;
    let keys = extract_keys(sample);
    assert_eq!(
        keys,
        vec!["Run", "{0} tests", "Settings", "Could not save: {0}"]
    );
}

#[test]
fn every_desktop_ui_string_has_a_simplified_chinese_translation() {
    let mut missing = Vec::new();
    let mut total = 0;
    for (file, src) in SOURCES {
        // Skip test modules so fixture strings never count as UI copy.
        let body = src.split("#[cfg(test)]").next().unwrap_or(src);
        for key in extract_keys(body) {
            total += 1;
            if !has_zh_translation(&key) {
                missing.push(format!("{file}: {key:?}"));
            }
        }
    }
    assert!(total > 150, "suspiciously few UI strings found: {total}");
    assert!(
        missing.is_empty(),
        "missing zh translations ({}):\n{}",
        missing.len(),
        missing.join("\n")
    );
}

#[test]
fn no_middle_dot_separator_in_desktop_sources() {
    const DOT: char = '\u{00B7}';
    let mut hits = Vec::new();
    for (file, src) in SOURCES {
        for (no, line) in src.lines().enumerate() {
            if line.contains(DOT) {
                hits.push(format!("{file}:{}: {}", no + 1, line.trim()));
            }
        }
    }
    assert!(
        hits.is_empty(),
        "middle dot separator found in desktop UI:\n{}",
        hits.join("\n")
    );
}
