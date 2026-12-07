//! Tab bodies and shared widgets. Each submodule adds one `impl App` block.

pub mod alerts_tab;
pub mod connections;
pub mod dashboard;
pub mod dump;
pub mod historical;
pub mod index_advisor;
pub mod innodb;
pub mod inspector;
pub mod lock_monitor;
pub mod replication;
pub mod sql_console;
pub mod table_browser;
pub mod top_sql;

use std::sync::atomic::{AtomicBool, Ordering};

use egui::{Color32, RichText};
use egui_plot::{Legend, Line, Plot, PlotPoints};

use crate::advisor::Severity;
use crate::db::queries::Grid;
use crate::model::{History, Metric};
use crate::profiles::Theme;

/// Status colours for one theme. Each pair (dark, light) is tuned for
/// at least 4.5:1 contrast against that theme's panel background.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub green: Color32,
    pub amber: Color32,
    pub red: Color32,
    pub blue: Color32,
    /// Background of the firing-alert banner.
    pub alert_bg: Color32,
}

pub const DARK_PALETTE: Palette = Palette {
    green: Color32::from_rgb(90, 200, 120),
    amber: Color32::from_rgb(230, 190, 80),
    red: Color32::from_rgb(220, 100, 100),
    blue: Color32::from_rgb(110, 170, 240),
    alert_bg: Color32::from_rgb(55, 20, 20),
};

/// Darker shades: the dark-theme amber, for one, is unreadable on white.
pub const LIGHT_PALETTE: Palette = Palette {
    green: Color32::from_rgb(25, 120, 60),
    amber: Color32::from_rgb(150, 95, 0),
    red: Color32::from_rgb(190, 50, 50),
    blue: Color32::from_rgb(30, 100, 200),
    alert_bg: Color32::from_rgb(255, 228, 228),
};

/// Whether the frame being drawn uses the dark theme. Set once per frame by
/// `App::ui`, so the colour helpers need no `Ui` handle at their call sites.
static DARK_MODE: AtomicBool = AtomicBool::new(true);

pub fn set_dark_mode(dark: bool) {
    DARK_MODE.store(dark, Ordering::Relaxed);
}

pub fn palette() -> &'static Palette {
    palette_for(DARK_MODE.load(Ordering::Relaxed))
}

pub fn palette_for(dark: bool) -> &'static Palette {
    if dark { &DARK_PALETTE } else { &LIGHT_PALETTE }
}

pub fn green() -> Color32 {
    palette().green
}

pub fn amber() -> Color32 {
    palette().amber
}

pub fn red() -> Color32 {
    palette().red
}

pub fn blue() -> Color32 {
    palette().blue
}

/// egui's preference for a saved theme choice.
pub fn theme_preference(t: Theme) -> egui::ThemePreference {
    match t {
        Theme::System => egui::ThemePreference::System,
        Theme::Light => egui::ThemePreference::Light,
        Theme::Dark => egui::ThemePreference::Dark,
    }
}

/// Share of the status colour in a progress bar's fill; the rest is the bar's
/// own background. Low enough that the label, drawn in the strong text
/// colour, stays readable over the filled part as well as the empty one.
const BAR_TINT_DARK: f32 = 0.45;
const BAR_TINT_LIGHT: f32 = 0.35;

/// `color` mixed into `bg` at `t` (0 = all background, 1 = all colour).
pub fn blend(color: Color32, bg: Color32, t: f32) -> Color32 {
    let mix = |c: u8, b: u8| (c as f32 * t + b as f32 * (1.0 - t)).round() as u8;
    Color32::from_rgb(
        mix(color.r(), bg.r()),
        mix(color.g(), bg.g()),
        mix(color.b(), bg.b()),
    )
}

/// Fill for a status progress bar under the given visuals.
pub fn bar_fill(color: Color32, v: &egui::Visuals) -> Color32 {
    let t = if v.dark_mode {
        BAR_TINT_DARK
    } else {
        BAR_TINT_LIGHT
    };
    blend(color, v.extreme_bg_color, t)
}

/// A progress bar coloured by status. egui would draw the label in the
/// selection colour straight over a saturated fill, which is unreadable in
/// both themes; here the fill is a tint and the label the strong text colour.
pub fn status_bar(
    ui: &mut egui::Ui,
    fraction: f32,
    color: Color32,
    text: String,
) -> egui::Response {
    let v = ui.visuals();
    let fill = bar_fill(color, v);
    let label = RichText::new(text).color(v.strong_text_color());
    ui.add(egui::ProgressBar::new(fraction).fill(fill).text(label))
}

pub fn severity_color(s: Severity) -> Color32 {
    match s {
        Severity::Info => blue(),
        Severity::Warn => amber(),
        Severity::High => red(),
    }
}

/// A labelled number card.
pub fn stat(ui: &mut egui::Ui, label: &str, value: String) {
    stat_colored(ui, label, value, None);
}

/// A stat card with an explanation on hover, for numbers whose meaning is not
/// obvious from the label.
pub fn stat_help(ui: &mut egui::Ui, label: &str, value: String, help: &str) {
    egui::Frame::group(ui.style())
        .show(ui, |ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(format!("{label} ⓘ")).small().weak());
                ui.label(RichText::new(value).heading());
            });
        })
        .response
        .on_hover_text(help);
}

pub fn stat_colored(ui: &mut egui::Ui, label: &str, value: String, color: Option<Color32>) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new(label).small().weak());
            let mut text = RichText::new(value).heading();
            if let Some(c) = color {
                text = text.color(c);
            }
            ui.label(text);
        });
    });
}

/// Plot of live (monotonic-seconds) series straight from `History`.
pub fn live_plot(ui: &mut egui::Ui, title: &str, history: &History, metrics: &[Metric]) {
    ui.label(RichText::new(title).strong());
    Plot::new(title)
        .height(150.0)
        .legend(Legend::default())
        .allow_scroll(false)
        .show(ui, |p| {
            for m in metrics {
                p.line(Line::new(m.label(), PlotPoints::from(history.points(*m))));
            }
        });
    ui.add_space(6.0);
}

/// Plot of stored series, x axis in unix seconds rendered as local clock time.
pub fn time_plot(ui: &mut egui::Ui, id: &str, series: &[(Metric, Vec<[f64; 2]>)], height: f32) {
    Plot::new(id)
        .height(height)
        .legend(Legend::default())
        .allow_scroll(false)
        .x_axis_formatter(|mark, _range| format_clock(mark.value))
        .label_formatter(|hover| {
            let (name, at) = match hover {
                egui_plot::HoverPosition::NearDataPoint {
                    plot_name,
                    position,
                    ..
                } => (*plot_name, *position),
                egui_plot::HoverPosition::Elsewhere { position } => ("", *position),
            };
            Some(format!("{name}  {}  {:.2}", format_clock(at.x), at.y))
        })
        .show(ui, |p| {
            for (metric, points) in series {
                p.line(Line::new(metric.label(), PlotPoints::from(points.clone())));
            }
        });
}

fn format_clock(unix_secs: f64) -> String {
    use chrono::{Local, TimeZone as _};
    match Local.timestamp_opt(unix_secs as i64, 0).single() {
        Some(dt) => dt.format("%H:%M:%S").to_string(),
        None => String::new(),
    }
}

pub fn format_datetime(unix_ms: i64) -> String {
    use chrono::{Local, TimeZone as _};
    match Local.timestamp_millis_opt(unix_ms).single() {
        Some(dt) => dt.format("%Y-%m-%d %H:%M:%S").to_string(),
        None => String::new(),
    }
}

/// Renders a generic result grid (EXPLAIN output and friends).
pub fn grid_table(ui: &mut egui::Ui, id: &str, grid: &Grid) {
    data_grid(ui, id, grid, None, false);
}

/// What the user did to a [`data_grid`] this frame.
#[derive(Debug, Default, Clone, Copy)]
pub struct GridResponse {
    /// Index of the column header that was clicked.
    pub header_clicked: Option<usize>,
    /// `(row, column)` of the clicked cell, when the grid is clickable.
    pub cell_clicked: Option<(usize, usize)>,
}

/// A result grid with clickable headers (sorting) and optionally clickable
/// cells (editing). `sort` is `(column, descending)` and only draws the arrow —
/// the caller decides whether sorting happens here or on the server.
pub fn data_grid(
    ui: &mut egui::Ui,
    id: &str,
    grid: &Grid,
    sort: Option<(usize, bool)>,
    clickable_cells: bool,
) -> GridResponse {
    let mut resp = GridResponse::default();
    if grid.columns.is_empty() {
        ui.label(RichText::new("(no columns)").weak());
        return resp;
    }

    // Fill the space the caller gave us instead of shrinking to content, so
    // the scrollbars sit at the edges of the area rather than mid-panel.
    egui::ScrollArea::both()
        .id_salt(id)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new(format!("{id}_grid"))
                .striped(true)
                .num_columns(grid.columns.len())
                .show(ui, |ui| {
                    for (i, c) in grid.columns.iter().enumerate() {
                        let arrow = match sort {
                            Some((col, desc)) if col == i => {
                                if desc {
                                    " ▼"
                                } else {
                                    " ▲"
                                }
                            }
                            _ => "",
                        };
                        let label = RichText::new(format!("{c}{arrow}")).strong();
                        if ui
                            .add(egui::Label::new(label).sense(egui::Sense::click()))
                            .on_hover_text("sort by this column")
                            .clicked()
                        {
                            resp.header_clicked = Some(i);
                        }
                    }
                    ui.end_row();

                    for (r, row) in grid.rows.iter().enumerate() {
                        for (c, cell) in row.iter().enumerate() {
                            let text = match cell {
                                Some(v) => RichText::new(one_line(v, 80)),
                                None => RichText::new("NULL").italics().weak(),
                            };
                            let widget = egui::Label::new(text).sense(if clickable_cells {
                                egui::Sense::click()
                            } else {
                                egui::Sense::hover()
                            });
                            let mut handle = ui.add(widget);
                            if let Some(v) = cell
                                && v.chars().count() > 80
                            {
                                handle = handle.on_hover_text(v);
                            }
                            if clickable_cells {
                                handle = handle.on_hover_text("click to edit");
                                if handle.clicked() {
                                    resp.cell_clicked = Some((r, c));
                                }
                            }
                        }
                        ui.end_row();
                    }
                });
        });

    resp
}

/// Sorted row order for client-side sorting, numeric when both cells parse.
pub fn sorted_order(grid: &Grid, sort: Option<(usize, bool)>) -> Vec<usize> {
    let mut order: Vec<usize> = (0..grid.rows.len()).collect();
    let Some((col, desc)) = sort else {
        return order;
    };
    order.sort_by(|&a, &b| {
        let x = grid.rows[a].get(col).and_then(|c| c.as_deref());
        let y = grid.rows[b].get(col).and_then(|c| c.as_deref());
        let ord = match (x, y) {
            (None, None) => std::cmp::Ordering::Equal,
            (None, Some(_)) => std::cmp::Ordering::Less,
            (Some(_), None) => std::cmp::Ordering::Greater,
            (Some(a), Some(b)) => match (a.parse::<f64>(), b.parse::<f64>()) {
                (Ok(a), Ok(b)) => a.partial_cmp(&b).unwrap_or(std::cmp::Ordering::Equal),
                _ => a.cmp(b),
            },
        };
        if desc { ord.reverse() } else { ord }
    });
    order
}

/// Reorders a grid's rows without touching the original.
pub fn reordered(grid: &Grid, order: &[usize]) -> Grid {
    Grid {
        columns: grid.columns.clone(),
        rows: order.iter().map(|&i| grid.rows[i].clone()).collect(),
        origins: grid.origins.clone(),
    }
}

/// Collapses whitespace and clips, keeping the full text as a hover.
pub fn one_line(s: &str, max: usize) -> String {
    let joined = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.chars().count() <= max {
        joined
    } else {
        joined.chars().take(max).collect::<String>() + "…"
    }
}

pub fn fmt_bytes(b: f64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = b;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.1} {}", UNITS[i])
}

pub fn fmt_count(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.1}B", n as f64 / 1e9)
    } else if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1e6)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}

/// Milliseconds, scaled to whatever unit keeps it readable.
pub fn fmt_ms(ms: f64) -> String {
    if ms >= 60_000.0 {
        format!("{:.1} min", ms / 60_000.0)
    } else if ms >= 1000.0 {
        format!("{:.2} s", ms / 1000.0)
    } else if ms >= 1.0 {
        format!("{ms:.1} ms")
    } else {
        format!("{:.0} µs", ms * 1000.0)
    }
}

pub fn fmt_duration(secs: u64) -> String {
    let (d, h, m) = (secs / 86400, (secs % 86400) / 3600, (secs % 3600) / 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{secs}s")
    }
}

/// Shown wherever a panel needs performance_schema and it is off.
pub fn perf_schema_warning(ui: &mut egui::Ui, what: &str) {
    ui.colored_label(
        amber(),
        format!("performance_schema is OFF — {what} unavailable. Enable it in my.cnf and restart."),
    );
}

pub fn not_connected(ui: &mut egui::Ui) {
    ui.add_space(20.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new("Not connected").weak());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG 2 relative luminance.
    fn luminance(c: Color32) -> f64 {
        let lin = |v: u8| {
            let s = v as f64 / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
    }

    fn contrast(a: Color32, b: Color32) -> f64 {
        let (la, lb) = (luminance(a), luminance(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    fn assert_readable(p: &Palette, v: &egui::Visuals, theme: &str) {
        for bg in [v.panel_fill, v.window_fill] {
            for (name, c) in [
                ("green", p.green),
                ("amber", p.amber),
                ("red", p.red),
                ("blue", p.blue),
            ] {
                let r = contrast(c, bg);
                assert!(r >= 4.5, "{theme} {name} on {bg:?}: {r:.2}:1");
            }
        }
        // The banner shows the red "ALERT" marker and plain text.
        let r = contrast(p.red, p.alert_bg);
        assert!(r >= 4.5, "{theme} red on alert_bg: {r:.2}:1");
        let r = contrast(v.text_color(), p.alert_bg);
        assert!(r >= 4.5, "{theme} text on alert_bg: {r:.2}:1");
    }

    #[test]
    fn both_palettes_are_readable_on_their_theme() {
        assert_readable(&DARK_PALETTE, &egui::Visuals::dark(), "dark");
        assert_readable(&LIGHT_PALETTE, &egui::Visuals::light(), "light");
    }

    #[test]
    fn status_bar_label_is_readable_on_fill_and_track() {
        for (v, p, theme) in [
            (egui::Visuals::dark(), &DARK_PALETTE, "dark"),
            (egui::Visuals::light(), &LIGHT_PALETTE, "light"),
        ] {
            let text = v.strong_text_color();
            let track = v.extreme_bg_color;
            assert!(contrast(text, track) >= 4.5, "{theme} label on empty track");
            for (name, c) in [("green", p.green), ("amber", p.amber), ("red", p.red)] {
                let fill = bar_fill(c, &v);
                let r = contrast(text, fill);
                assert!(r >= 4.5, "{theme} label on {name} fill: {r:.2}:1");
                // The filled part must still stand out from the empty track.
                let r = contrast(fill, track);
                assert!(r >= 1.4, "{theme} {name} fill vs track: {r:.2}:1");
            }
        }
    }

    #[test]
    fn blend_ends_are_the_inputs() {
        let (c, bg) = (Color32::from_rgb(200, 100, 0), Color32::from_gray(10));
        assert_eq!(blend(c, bg, 1.0), c);
        assert_eq!(blend(c, bg, 0.0), bg);
    }

    #[test]
    fn palette_follows_dark_mode() {
        // Pure lookup: flipping the shared flag here would race other tests.
        assert_eq!(palette_for(false), &LIGHT_PALETTE);
        assert_eq!(palette_for(true), &DARK_PALETTE);
    }

    #[test]
    fn theme_choice_maps_to_egui() {
        assert_eq!(
            theme_preference(Theme::System),
            egui::ThemePreference::System
        );
        assert_eq!(theme_preference(Theme::Light), egui::ThemePreference::Light);
        assert_eq!(theme_preference(Theme::Dark), egui::ThemePreference::Dark);
    }
}
