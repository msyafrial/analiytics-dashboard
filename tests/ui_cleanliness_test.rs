use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

const TRACKED_UI_FILES: &[(&str, &str, &str)] = &[
    (
        "resources/css/app.css",
        "css",
        include_str!("../resources/css/app.css"),
    ),
    (
        "resources/ts/app.ts",
        "ts",
        include_str!("../resources/ts/app.ts"),
    ),
    (
        "resources/ts/canvas_perf.ts",
        "ts",
        include_str!("../resources/ts/canvas_perf.ts"),
    ),
    (
        "resources/ts/canvas_proximity.ts",
        "ts",
        include_str!("../resources/ts/canvas_proximity.ts"),
    ),
    (
        "resources/ts/canvas_rssi.ts",
        "ts",
        include_str!("../resources/ts/canvas_rssi.ts"),
    ),
    (
        "resources/ts/combobox.ts",
        "ts",
        include_str!("../resources/ts/combobox.ts"),
    ),
    (
        "resources/ts/command_palette.ts",
        "ts",
        include_str!("../resources/ts/command_palette.ts"),
    ),
    (
        "resources/ts/ws_viewport.ts",
        "ts",
        include_str!("../resources/ts/ws_viewport.ts"),
    ),
    (
        "resources/views/audit/index.html",
        "html",
        include_str!("../resources/views/audit/index.html"),
    ),
    (
        "resources/views/auth/login.html",
        "html",
        include_str!("../resources/views/auth/login.html"),
    ),
    (
        "resources/views/brokers/index.html",
        "html",
        include_str!("../resources/views/brokers/index.html"),
    ),
    (
        "resources/views/dashboard/index.html",
        "html",
        include_str!("../resources/views/dashboard/index.html"),
    ),
    (
        "resources/views/layouts/app.html",
        "html",
        include_str!("../resources/views/layouts/app.html"),
    ),
    (
        "resources/views/partials/analytics_strip.html",
        "html",
        include_str!("../resources/views/partials/analytics_strip.html"),
    ),
    (
        "resources/views/partials/command_bar_status.html",
        "html",
        include_str!("../resources/views/partials/command_bar_status.html"),
    ),
    (
        "resources/views/partials/dropped_panel.html",
        "html",
        include_str!("../resources/views/partials/dropped_panel.html"),
    ),
    (
        "resources/views/partials/fifo_rows.html",
        "html",
        include_str!("../resources/views/partials/fifo_rows.html"),
    ),
    (
        "resources/views/partials/gateways_matrix.html",
        "html",
        include_str!("../resources/views/partials/gateways_matrix.html"),
    ),
    (
        "resources/views/partials/icon_sprite.html",
        "html",
        include_str!("../resources/views/partials/icon_sprite.html"),
    ),
    (
        "resources/views/partials/kpi_grid.html",
        "html",
        include_str!("../resources/views/partials/kpi_grid.html"),
    ),
    (
        "resources/views/partials/mac_options.html",
        "html",
        include_str!("../resources/views/partials/mac_options.html"),
    ),
    (
        "resources/views/partials/raw44_drawer.html",
        "html",
        include_str!("../resources/views/partials/raw44_drawer.html"),
    ),
    (
        "resources/views/partials/reader_beacon_options.html",
        "html",
        include_str!("../resources/views/partials/reader_beacon_options.html"),
    ),
    (
        "resources/views/partials/reader_command_bar_status.html",
        "html",
        include_str!("../resources/views/partials/reader_command_bar_status.html"),
    ),
    (
        "resources/views/partials/reader_dropped_panel.html",
        "html",
        include_str!("../resources/views/partials/reader_dropped_panel.html"),
    ),
    (
        "resources/views/partials/reader_fifo_rows.html",
        "html",
        include_str!("../resources/views/partials/reader_fifo_rows.html"),
    ),
    (
        "resources/views/partials/reader_fleet_matrix.html",
        "html",
        include_str!("../resources/views/partials/reader_fleet_matrix.html"),
    ),
    (
        "resources/views/partials/reader_kpi_grid.html",
        "html",
        include_str!("../resources/views/partials/reader_kpi_grid.html"),
    ),
    (
        "resources/views/partials/reader_unique_cards.html",
        "html",
        include_str!("../resources/views/partials/reader_unique_cards.html"),
    ),
    (
        "resources/views/partials/unique_cards.html",
        "html",
        include_str!("../resources/views/partials/unique_cards.html"),
    ),
    (
        "resources/views/partials/unique_ibeacons.html",
        "html",
        include_str!("../resources/views/partials/unique_ibeacons.html"),
    ),
    (
        "resources/views/reader/index.html",
        "html",
        include_str!("../resources/views/reader/index.html"),
    ),
    (
        "public/build/app.css",
        "css",
        include_str!("../public/build/app.css"),
    ),
    (
        "public/build/app.js",
        "js",
        include_str!("../public/build/app.js"),
    ),
];

fn collect_relative_paths(manifest: &Path, dir: &Path, out: &mut BTreeSet<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_relative_paths(manifest, &path, out);
        } else if path.is_file()
            && let Ok(rel) = path.strip_prefix(manifest)
        {
            out.insert(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

fn has_line_comment(line: &str) -> bool {
    let mut chars = line.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if ch == '/' && chars.peek().is_some_and(|(_, next)| *next == '/') {
            let prev = idx
                .checked_sub(1)
                .and_then(|p| line.as_bytes().get(p))
                .copied();
            if prev != Some(b':') {
                return true;
            }
        }
    }
    false
}

#[test]
fn ui_sources_and_bundles_contain_zero_comments_and_no_test_toggles() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let roots = [
        manifest.join("resources/views"),
        manifest.join("resources/css"),
        manifest.join("resources/ts"),
        manifest.join("public/build"),
    ];

    let mut disk_paths = BTreeSet::new();
    for root in &roots {
        assert!(
            root.exists(),
            "missing required UI path: {}",
            root.display()
        );
        collect_relative_paths(manifest, root, &mut disk_paths);
    }

    let expected_paths: BTreeSet<String> = TRACKED_UI_FILES
        .iter()
        .map(|(p, _, _)| (*p).to_owned())
        .collect();
    assert_eq!(
        disk_paths, expected_paths,
        "UI source/bundle file set on disk must match tracked audit inventory 1-to-1"
    );

    for &(display, ext, content) in TRACKED_UI_FILES {
        match ext {
            "html" => {
                assert!(!content.contains("<!--"), "HTML comment found in {display}");
                assert!(
                    !content.contains("-->"),
                    "HTML comment end found in {display}"
                );
                assert!(!content.contains("{#"), "Jinja comment found in {display}");
                assert!(
                    !content.contains("#}"),
                    "Jinja comment end found in {display}"
                );
                let lower = content.to_ascii_lowercase();
                assert!(
                    !lower.contains("start test"),
                    "forbidden Start Test button in {display}"
                );
                assert!(
                    !lower.contains("stop test"),
                    "forbidden Stop Test button in {display}"
                );
            }
            "css" => {
                assert!(
                    !content.contains("/*"),
                    "CSS block comment found in {display}"
                );
                assert!(
                    !content.contains("*/"),
                    "CSS block comment end found in {display}"
                );
                for line in content.lines() {
                    assert!(
                        !has_line_comment(line),
                        "CSS line comment found in {display}"
                    );
                }
            }
            "ts" | "js" => {
                assert!(
                    !content.contains("/*"),
                    "Script block comment found in {display}"
                );
                assert!(
                    !content.contains("*/"),
                    "Script block comment end found in {display}"
                );
                for line in content.lines() {
                    assert!(
                        !has_line_comment(line),
                        "Script line comment found in {display}"
                    );
                }
            }
            _ => {}
        }
    }
}
