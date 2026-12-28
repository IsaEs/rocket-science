// Developer-only GPUI 0.3.0 offscreen probe, for a disposable checkout of
// zed-industries/gpui at dae5f99965b8da7f845223060411f6ad9058de72.
// This is NOT built by TED and NOT a native startup/PTY/VDI acceptance test.
// See README.md. Use the generated TSV from fixture.py alongside this file.

use std::{borrow::Cow, fmt, time::Duration};

use gpui::{
    App, BenchAppContext, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, px, rgb, size,
};

const ROWS: &str = include_str!("rocket-science-fixture.tsv");
const FONT: &[u8] = include_bytes!("../../../assets/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf");

#[derive(Clone, Copy)]
enum Scenario {
    Issues(usize),
    Output,
    Diff,
}

impl fmt::Display for Scenario {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Issues(n) => write!(f, "issues-{n}-filter"),
            Self::Output => write!(f, "output-500-filter"),
            Self::Diff => write!(f, "diff-1000-refresh"),
        }
    }
}

impl Scenario {
    fn prefix(self) -> &'static str {
        match self {
            Self::Issues(_) => "issue\t",
            Self::Output => "output\t",
            Self::Diff => "diff\t",
        }
    }

    fn total(self) -> usize {
        match self {
            Self::Issues(n) => n,
            Self::Output => 500,
            Self::Diff => 1000,
        }
    }

    fn filtered(self) -> usize {
        match self {
            Self::Issues(500) => 111,
            Self::Issues(2000) => 1111,
            Self::Output => 250,
            Self::Diff => 1000,
            Self::Issues(_) => unreachable!("only the declared fixture sizes are supported"),
        }
    }
}

struct Row {
    text: SharedString,
    matched: bool,
}

struct Probe {
    scenario: Scenario,
    rows: Vec<Row>,
    filtered: bool,
    rendered_count: usize,
}

impl Probe {
    fn new(scenario: Scenario) -> Self {
        let rows: Vec<Row> = ROWS
            .lines()
            .filter_map(|line| line.strip_prefix(scenario.prefix()))
            .take(scenario.total())
            .map(|line| {
                let matched = match scenario {
                    Scenario::Issues(_) => line.to_ascii_lowercase().contains("synthetic issue 1"),
                    Scenario::Output => line.starts_with("jira\t"),
                    Scenario::Diff => true,
                };
                Row {
                    text: line.replace('\t', "    ").into(),
                    matched,
                }
            })
            .collect();
        assert_eq!(rows.len(), scenario.total());
        assert_eq!(
            rows.iter().filter(|row| row.matched).count(),
            scenario.filtered()
        );
        Self {
            scenario,
            rows,
            filtered: false,
            rendered_count: 0,
        }
    }
}

impl Render for Probe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.rendered_count = self
            .rows
            .iter()
            .filter(|row| !self.filtered || row.matched)
            .count();
        div()
            .id("rocket-science-probe")
            .size_full()
            .bg(rgb(0xffffff))
            .text_color(rgb(0x111827))
            .font_family("IBM Plex Sans")
            .text_size(px(14.))
            .overflow_y_scroll()
            .child(
                div().flex().flex_col().w_full().children(
                    self.rows
                        .iter()
                        .filter(|row| !self.filtered || row.matched)
                        .map(|row| {
                            div()
                                .h(px(28.))
                                .flex_none()
                                .border_b_1()
                                .border_color(rgb(0xdddddd))
                                .child(row.text.clone())
                        }),
                ),
            )
    }
}

fn scenarios() -> Vec<Scenario> {
    vec![
        Scenario::Issues(500),
        Scenario::Issues(2000),
        Scenario::Output,
        Scenario::Diff,
    ]
}

#[gpui::bench(inputs = scenarios(), input_name = "frame", group = "RocketScienceRows", fps = 60)]
fn rows(scenario: &Scenario, cx: &mut BenchAppContext) {
    let scenario = *scenario;
    cx.update(|cx: &mut App| cx.text_system().add_fonts(vec![Cow::Borrowed(FONT)]))
        .expect("could not load fixture font");

    let mut window = cx.add_empty_window();
    window.simulate_resize(size(px(1280.), px(820.)));
    let probe: Entity<Probe> =
        window.update(|window, cx| window.replace_root(cx, |_, _| Probe::new(scenario)));
    cx.run_until_idle();
    window.update(|window, _| window.refresh());
    cx.run_until_idle();
    window.update(|window, cx| {
        assert_eq!(probe.read(cx).rendered_count, scenario.total());
        let counts = window.rendered_scene().primitive_counts();
        assert!(
            counts.monochrome_sprites + counts.subpixel_sprites > 0,
            "no glyphs drawn"
        );
    });

    // Count/filter correctness is validated each iteration, not merely latency.
    cx.bench_renderer(probe.clone(), |view, window, cx| {
        view.filtered = !view.filtered;
        let expected = if view.filtered {
            view.scenario.filtered()
        } else {
            view.scenario.total()
        };
        assert_eq!(
            view.rows
                .iter()
                .filter(|r| !view.filtered || r.matched)
                .count(),
            expected
        );
        window.refresh();
        cx.notify();
    });
    window.update(|window, _| window.refresh());
    cx.run_until_idle();
    window.update(|window, cx| {
        let state = probe.read(cx);
        assert_eq!(
            state.rendered_count,
            if state.filtered {
                scenario.filtered()
            } else {
                scenario.total()
            }
        );
        let counts = window.rendered_scene().primitive_counts();
        assert!(
            counts.monochrome_sprites + counts.subpixel_sprites > 0,
            "no glyphs drawn"
        );
    });
}

gpui::bench_group! {
    name = benches;
    config = criterion::Criterion::default()
        .sample_size(20)
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(3))
        .without_plots();
    targets = rows
}
gpui::bench_main!(benches);
