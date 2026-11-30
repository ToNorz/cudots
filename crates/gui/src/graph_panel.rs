//! The code graph explorer: symbol search with callers, callees and impact,
//! shown as a drawn graph or as lists.
//!
//! Queries run on background threads when something changes, never while
//! drawing.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use app::{EntryKind, Session, Status};
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    clipboard::Clipboard,
    h_flex,
    input::{Input, InputEvent, InputState, MoveDown, MoveUp},
    scroll::ScrollableElement as _,
    spinner::Spinner,
    v_flex, ActiveTheme as _, IconName, Selectable as _, Sizable as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use graph::{CodebaseGraph, Node, NodeKind};

use crate::theme::Palette;

/// Most symbols loaded into the panel.
const NODE_LIMIT: usize = 200_000;
const IMPACT_DEPTH: usize = 2;
const ROW_HEIGHT: f32 = 26.;
/// Most callers or callees drawn on one side of the graph view.
const GRAPH_SIDE_LIMIT: usize = 12;
const PILL_HEIGHT: f32 = 24.;
/// Column edges as fractions of the graph width: callers end at the first,
/// the selected symbol spans the middle two, callees start at the last.
const COLUMNS: [f32; 4] = [0.30, 0.40, 0.60, 0.70];

/// How the selected symbol's relationships are shown.
#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    /// Callers left, the symbol in the middle, callees right, with edges.
    Graph,
    /// Callers, callees and impact as lists.
    List,
}

/// The selected symbol's direct callers and callees, for the graph view.
#[derive(Default)]
struct Neighborhood {
    callers: Vec<Node>,
    callees: Vec<Node>,
}

/// One box on a side of the graph view.
enum SideItem {
    Node(Node),
    /// Stands in for this many symbols that did not fit.
    More(usize),
}

/// The loaded symbols with their lowercased names, for searching.
#[derive(Default)]
struct Symbols {
    nodes: Vec<Node>,
    lower: Vec<(String, String)>,
}

enum DetailRow {
    Header(SharedString),
    Node(Node),
    Empty(&'static str),
}

pub struct GraphPanel {
    session: Entity<Session>,
    search: Entity<InputState>,
    symbols: Symbols,
    /// Indices into `symbols.nodes` that match the search.
    matches: Vec<usize>,
    selected: Option<Node>,
    details: Vec<DetailRow>,
    /// `None` while the selection's relationships load.
    neighborhood: Option<Neighborhood>,
    view: View,
    error: Option<SharedString>,
    visible: bool,
    /// The graph may have changed since it was last read.
    stale: bool,
    loading: bool,
    load_task: Option<Task<()>>,
    detail_task: Option<Task<()>>,
    entry_count: usize,
    was_idle: bool,
    list_scroll: UniformListScrollHandle,
    detail_scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

/// Emitted when the user closes the panel.
pub struct Closed;

impl EventEmitter<Closed> for GraphPanel {}

impl GraphPanel {
    pub fn new(session: Entity<Session>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search symbols"));
        let subscriptions = vec![
            cx.subscribe(&search, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.refilter(cx);
                    this.list_scroll.scroll_to_item(0, ScrollStrategy::Top);
                }
            }),
            cx.observe(&session, |this, _, cx| this.session_changed(cx)),
        ];
        let entry_count = session.read(cx).entries().len();
        Self {
            session,
            search,
            symbols: Symbols::default(),
            matches: Vec::new(),
            selected: None,
            details: Vec::new(),
            neighborhood: None,
            view: View::Graph,
            error: None,
            visible: false,
            stale: true,
            loading: false,
            load_task: None,
            detail_task: None,
            entry_count,
            was_idle: true,
            list_scroll: UniformListScrollHandle::new(),
            detail_scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    pub fn set_visible(&mut self, visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.visible = visible;
        if visible {
            self.search
                .update(cx, |search, cx| search.focus(window, cx));
            self.reload_if_stale(cx);
        }
    }

    /// Indexing reports in the entries, and the agent may edit files while it
    /// works, so either one means the graph should be read again.
    fn session_changed(&mut self, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let entries = session.entries();
        let reported = entries
            .iter()
            .skip(self.entry_count)
            .any(|entry| matches!(entry.kind, EntryKind::System | EntryKind::Error));
        let idle = session.status() == Status::Idle;
        let finished = idle && !self.was_idle;
        self.entry_count = entries.len();
        self.was_idle = idle;
        if reported || finished {
            self.stale = true;
            self.reload_if_stale(cx);
        }
    }

    fn reload_if_stale(&mut self, cx: &mut Context<Self>) {
        if !self.visible || !self.stale || self.loading {
            return;
        }
        let Some(graph) = self.session.read(cx).graph() else {
            self.error = Some("No code graph is available.".into());
            cx.notify();
            return;
        };
        self.stale = false;
        self.loading = true;
        let query = cx.background_spawn(async move { load_symbols(&graph) });
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = query.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(symbols) => {
                        this.error = None;
                        this.symbols = symbols;
                        this.refilter(cx);
                        this.reselect(cx);
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                // Something may have changed while this load was running.
                this.reload_if_stale(cx);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Keeps the selection across a reload, or picks the first symbol.
    fn reselect(&mut self, cx: &mut Context<Self>) {
        let kept = self.selected.as_ref().and_then(|selected| {
            self.symbols
                .nodes
                .iter()
                .find(|node| node.id == selected.id)
                .cloned()
        });
        let next = kept.or_else(|| {
            self.matches
                .first()
                .map(|&index| self.symbols.nodes[index].clone())
        });
        match next {
            Some(node) => self.select(node, cx),
            None => {
                self.selected = None;
                self.details.clear();
            }
        }
    }

    /// Names matching exactly come first, then prefixes, other name matches
    /// and finally path matches.
    fn refilter(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_lowercase();
        if query.is_empty() {
            self.matches = (0..self.symbols.nodes.len()).collect();
        } else {
            let mut ranked: Vec<(u8, usize)> = self
                .symbols
                .lower
                .iter()
                .enumerate()
                .filter_map(|(index, (name, path))| {
                    let rank = if *name == query {
                        0
                    } else if name.starts_with(&query) {
                        1
                    } else if name.contains(&query) {
                        2
                    } else if path.contains(&query) {
                        3
                    } else {
                        return None;
                    };
                    Some((rank, index))
                })
                .collect();
            ranked.sort_unstable();
            self.matches = ranked.into_iter().map(|(_, index)| index).collect();
        }
        cx.notify();
    }

    fn select(&mut self, node: Node, cx: &mut Context<Self>) {
        let same = self
            .selected
            .as_ref()
            .is_some_and(|selected| selected.id == node.id);
        let id = node.id.clone();
        self.selected = Some(node);
        if !same {
            self.details = vec![DetailRow::Empty("Loading relationships...")];
            self.neighborhood = None;
            self.detail_scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        let Some(graph) = self.session.read(cx).graph() else {
            return;
        };
        let query = cx.background_spawn(async move { load_details(&graph, &id) });
        // Replacing the task cancels the query for an earlier selection.
        self.detail_task = Some(cx.spawn(async move |this, cx| {
            let (details, neighborhood) = query.await;
            this.update(cx, |this, cx| {
                this.details = details;
                this.neighborhood = Some(neighborhood);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        let count = self.matches.len();
        if count == 0 {
            return;
        }
        let current = self.selected.as_ref().and_then(|selected| {
            self.matches
                .iter()
                .position(|&index| self.symbols.nodes[index].id == selected.id)
        });
        let next = match current {
            Some(row) if down => (row + 1) % count,
            Some(row) => (row + count - 1) % count,
            None => 0,
        };
        let node = self.symbols.nodes[self.matches[next]].clone();
        self.list_scroll
            .scroll_to_item(next, ScrollStrategy::Nearest);
        cx.stop_propagation();
        self.select(node, cx);
    }

    fn node_row(&self, id: ElementId, node: &Node, cx: &mut Context<Self>) -> AnyElement {
        let kind_color = kind_color(&node.kind, cx);
        let theme = cx.theme();
        let palette = *cx.global::<Palette>();
        let selected = self
            .selected
            .as_ref()
            .is_some_and(|selected| selected.id == node.id);
        let clicked = node.clone();

        h_flex()
            .id(id)
            .w_full()
            .h(px(ROW_HEIGHT))
            .items_center()
            .gap_2()
            .px_3()
            .text_xs()
            .cursor_pointer()
            .when(selected, |this| this.bg(theme.accent))
            .hover(|style| style.bg(theme.accent))
            .child(
                div()
                    .w(px(64.))
                    .flex_shrink_0()
                    .truncate()
                    .text_color(kind_color)
                    .child(node.kind.to_string()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .max_w(relative(0.5))
                    .truncate()
                    .text_color(palette.text_bright)
                    .child(node.name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(palette.text_dim)
                    .child(location(node)),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.select(clicked.clone(), cx)))
            .into_any_element()
    }

    fn detail_row(&self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let line = h_flex()
            .w_full()
            .h(px(ROW_HEIGHT))
            .items_center()
            .px_3()
            .text_xs();
        match self.details.get(row) {
            Some(DetailRow::Header(title)) => line
                .font_weight(FontWeight::BOLD)
                .text_color(cx.global::<Palette>().accent_text)
                .child(title.clone())
                .into_any_element(),
            Some(DetailRow::Node(node)) => self.node_row(("detail", row).into(), node, cx),
            Some(DetailRow::Empty(text)) => line
                .text_color(cx.global::<Palette>().text_dim)
                .child(*text)
                .into_any_element(),
            None => line.into_any_element(),
        }
    }

    /// Callers on the left, `node` in the middle, callees on the right, with
    /// an edge from each caller to `node` and from `node` to each callee.
    fn render_graph(&self, node: &Node, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.global::<Palette>();
        let Some(neighborhood) = &self.neighborhood else {
            return div()
                .flex_1()
                .px_3()
                .py_2()
                .text_xs()
                .text_color(palette.text_dim)
                .child("Loading relationships...")
                .into_any_element();
        };
        let theme = cx.theme().clone();
        let callers = side_items(&neighborhood.callers);
        let callees = side_items(&neighborhood.callees);
        let caller_color = theme.info.opacity(0.7);
        let callee_color = theme.success.opacity(0.7);

        // Pills sit in equal-height slots spread with `justify_around`, so
        // slot `i` of `n` is centered at (i + 0.5) / n of the height. The
        // edges use the same arithmetic to meet the pills.
        let (caller_count, callee_count) = (callers.len(), callees.len());
        let edges = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let x = |fraction: f32| bounds.origin.x + bounds.size.width * fraction;
                let y = |slot: usize, count: usize| {
                    bounds.origin.y + bounds.size.height * ((slot as f32 + 0.5) / count as f32)
                };
                let middle = point(x(COLUMNS[1]), y(0, 1));
                for slot in 0..caller_count {
                    let from = point(x(COLUMNS[0]), y(slot, caller_count));
                    draw_edge(window, from, middle, caller_color);
                }
                let middle = point(x(COLUMNS[2]), y(0, 1));
                for slot in 0..callee_count {
                    let to = point(x(COLUMNS[3]), y(slot, callee_count));
                    draw_edge(window, middle, to, callee_color);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let column = |width: f32| {
            v_flex()
                .flex_shrink_0()
                .h_full()
                .w(relative(width))
                .justify_around()
        };
        let empty = |text: &'static str| {
            div()
                .text_xs()
                .text_color(palette.text_dim)
                .child(text)
                .into_any_element()
        };
        let caller_pills: Vec<AnyElement> = if callers.is_empty() {
            vec![empty("no callers")]
        } else {
            callers
                .iter()
                .enumerate()
                .map(|(i, item)| self.graph_pill(("caller", i).into(), item, cx))
                .collect()
        };
        let callee_pills: Vec<AnyElement> = if callees.is_empty() {
            vec![empty("no callees")]
        } else {
            callees
                .iter()
                .enumerate()
                .map(|(i, item)| self.graph_pill(("callee", i).into(), item, cx))
                .collect()
        };
        let center = h_flex()
            .w_full()
            .h(px(PILL_HEIGHT))
            .px_2()
            .justify_center()
            .rounded_md()
            .border_1()
            .border_color(theme.primary)
            .bg(theme.accent)
            .text_xs()
            .font_weight(FontWeight::BOLD)
            .text_color(palette.text_bright)
            .child(div().min_w_0().truncate().child(node.name.clone()));

        v_flex()
            .flex_1()
            .min_h_0()
            .px_3()
            .py_2()
            .gap_1()
            .child(
                h_flex()
                    .justify_between()
                    .text_xs()
                    .text_color(palette.text_dim)
                    .child(format!("Callers ({})", neighborhood.callers.len()))
                    .child(format!("Callees ({})", neighborhood.callees.len())),
            )
            .child(
                h_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(edges)
                    .child(column(COLUMNS[0]).items_end().children(caller_pills))
                    .child(div().flex_shrink_0().w(relative(COLUMNS[1] - COLUMNS[0])))
                    .child(column(COLUMNS[2] - COLUMNS[1]).child(center))
                    .child(div().flex_shrink_0().w(relative(COLUMNS[3] - COLUMNS[2])))
                    .child(column(1. - COLUMNS[3]).items_start().children(callee_pills)),
            )
            .into_any_element()
    }

    /// A clickable box for a neighbor; clicking it re-centers the graph.
    fn graph_pill(&self, id: ElementId, item: &SideItem, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.global::<Palette>();
        let pill = h_flex()
            .h(px(PILL_HEIGHT))
            .max_w_full()
            .min_w_0()
            .px_2()
            .items_center()
            .text_xs();
        match item {
            SideItem::More(count) => pill
                .text_color(palette.text_dim)
                .child(format!("+{count} more"))
                .into_any_element(),
            SideItem::Node(node) => {
                let border = kind_color(&node.kind, cx).opacity(0.6);
                let hover = cx.theme().accent;
                let clicked = node.clone();
                pill.id(id)
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .bg(palette.card)
                    .cursor_pointer()
                    .hover(|style| style.bg(hover))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(palette.text_bright)
                            .child(node.name.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.select(clicked.clone(), cx)))
                    .into_any_element()
            }
        }
    }

    fn render_selected(&self, node: &Node, cx: &App) -> impl IntoElement {
        let palette = *cx.global::<Palette>();
        let location = location(node);

        v_flex()
            .flex_shrink_0()
            .px_3()
            .py_2()
            .gap_1()
            .border_t_1()
            .border_b_1()
            .border_color(palette.border_muted)
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette.text_bright)
                            .child(format!("{} ({})", node.name, node.kind)),
                    )
                    .child(
                        Clipboard::new("copy-location")
                            .value(location.clone())
                            .tooltip("Copy path and line"),
                    ),
            )
            .child(
                div()
                    .truncate()
                    .text_xs()
                    .text_color(palette.text_main)
                    .child(location),
            )
            .child(
                div()
                    .truncate()
                    .text_xs()
                    .text_color(palette.text_dim)
                    .child(node.id.clone()),
            )
    }
}

impl Render for GraphPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let palette = *cx.global::<Palette>();
        let total = self.symbols.nodes.len();
        let count = self.matches.len();
        let detail_count = self.details.len();
        let capped = if total >= NODE_LIMIT { "first " } else { "" };

        v_flex()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .bg(palette.card)
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette.text_bright)
                            .child("Code graph"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("{count} of {capped}{total} symbols")),
                    )
                    .when(self.loading, |this| this.child(Spinner::new().small()))
                    .child(
                        Button::new("view-graph")
                            .ghost()
                            .xsmall()
                            .label("Graph")
                            .selected(self.view == View::Graph)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.view = View::Graph;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("view-list")
                            .ghost()
                            .xsmall()
                            .label("List")
                            .selected(self.view == View::List)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.view = View::List;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("reindex")
                            .outline()
                            .xsmall()
                            .icon(IconName::RefreshCw)
                            .label("Re-index")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.session.update(cx, |session, cx| {
                                    session.reindex();
                                    cx.notify();
                                });
                            })),
                    )
                    .child(
                        Button::new("close-graph")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .tooltip("Close (Cmd+G)")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Closed))),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px_3()
                    .pb_2()
                    .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(false, cx)))
                    .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.step(true, cx)))
                    .child(Input::new(&self.search).small().cleanable(true)),
            )
            .children(self.error.clone().map(|error| {
                div()
                    .px_3()
                    .pb_2()
                    .text_xs()
                    .text_color(theme.danger)
                    .child(error)
            }))
            .child(if count == 0 {
                div()
                    .flex_1()
                    .px_3()
                    .text_xs()
                    .text_color(palette.text_dim)
                    .child(if self.loading {
                        "Loading symbols..."
                    } else if total == 0 {
                        "The graph is empty. Re-index to scan the project."
                    } else {
                        "No matching symbols."
                    })
                    .into_any_element()
            } else {
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "symbols",
                            count,
                            cx.processor(|this, range: Range<usize>, _, cx| {
                                range
                                    .filter_map(|row| {
                                        let &index = this.matches.get(row)?;
                                        let node = this.symbols.nodes.get(index)?;
                                        Some(this.node_row(("symbol", row).into(), node, cx))
                                    })
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(&self.list_scroll)
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.list_scroll)
                    .into_any_element()
            })
            .children(self.selected.as_ref().map(|node| {
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_selected(node, cx))
                    .when(self.view == View::Graph, |this| {
                        this.child(self.render_graph(node, cx))
                    })
                    .when(self.view == View::List, |this| {
                        this.child(
                            div()
                                .relative()
                                .flex_1()
                                .min_h_0()
                                .child(
                                    uniform_list(
                                        "relationships",
                                        detail_count,
                                        cx.processor(|this, range: Range<usize>, _, cx| {
                                            range
                                                .map(|row| this.detail_row(row, cx))
                                                .collect::<Vec<_>>()
                                        }),
                                    )
                                    .track_scroll(&self.detail_scroll)
                                    .size_full(),
                                )
                                .vertical_scrollbar(&self.detail_scroll),
                        )
                    })
            }))
    }
}

fn location(node: &Node) -> String {
    match node.start_line {
        Some(line) => format!("{}:{line}", node.path),
        None => node.path.clone(),
    }
}

fn load_symbols(graph: &Arc<CodebaseGraph>) -> Result<Symbols, String> {
    let nodes = graph
        .get_all_nodes(NODE_LIMIT)
        .map_err(|error| format!("Could not read the graph: {error}"))?;
    let lower = nodes
        .iter()
        .map(|node| (node.name.to_lowercase(), node.path.to_lowercase()))
        .collect();
    Ok(Symbols { nodes, lower })
}

fn kind_color(kind: &NodeKind, cx: &App) -> Hsla {
    let theme = cx.theme();
    match kind {
        NodeKind::Function | NodeKind::Method => theme.success,
        NodeKind::Struct | NodeKind::Class => cx.global::<Palette>().accent_text,
        NodeKind::File => theme.info,
        _ => theme.muted_foreground,
    }
}

/// Up to `GRAPH_SIDE_LIMIT` boxes, the last one standing in for the rest.
fn side_items(nodes: &[Node]) -> Vec<SideItem> {
    if nodes.len() <= GRAPH_SIDE_LIMIT {
        return nodes.iter().cloned().map(SideItem::Node).collect();
    }
    let shown = GRAPH_SIDE_LIMIT - 1;
    let mut items: Vec<SideItem> = nodes[..shown].iter().cloned().map(SideItem::Node).collect();
    items.push(SideItem::More(nodes.len() - shown));
    items
}

/// A left-to-right curve from `from` to `to` with an arrowhead at `to`.
fn draw_edge(window: &mut Window, from: Point<Pixels>, to: Point<Pixels>, color: Hsla) {
    let bend = (to.x - from.x) * 0.5;
    let mut curve = PathBuilder::stroke(px(1.5));
    curve.move_to(from);
    curve.cubic_bezier_to(to, point(from.x + bend, from.y), point(to.x - bend, to.y));
    if let Ok(path) = curve.build() {
        window.paint_path(path, color);
    }
    let mut head = PathBuilder::stroke(px(1.5));
    head.move_to(point(to.x - px(6.), to.y - px(4.)));
    head.line_to(to);
    head.line_to(point(to.x - px(6.), to.y + px(4.)));
    if let Ok(path) = head.build() {
        window.paint_path(path, color);
    }
}

/// Drops repeated symbols, keeping the first of each.
fn unique(mut nodes: Vec<Node>) -> Vec<Node> {
    let mut seen = HashSet::new();
    nodes.retain(|node| seen.insert(node.id.clone()));
    nodes
}

fn load_details(graph: &Arc<CodebaseGraph>, id: &str) -> (Vec<DetailRow>, Neighborhood) {
    let callers = graph.get_callers(id).map_err(|error| error.to_string());
    let callees = graph.get_callees(id).map_err(|error| error.to_string());
    let neighborhood = Neighborhood {
        callers: unique(callers.clone().unwrap_or_default()),
        callees: unique(callees.clone().unwrap_or_default()),
    };
    let mut rows = Vec::new();
    let mut section = |title: &str, empty, result: Result<Vec<Node>, String>| match result {
        Ok(nodes) => {
            rows.push(DetailRow::Header(
                format!("{title} ({})", nodes.len()).into(),
            ));
            if nodes.is_empty() {
                rows.push(DetailRow::Empty(empty));
            }
            rows.extend(nodes.into_iter().map(DetailRow::Node));
        }
        Err(error) => {
            rows.push(DetailRow::Header(format!("{title}: {error}").into()));
        }
    };
    section("Callers", "No direct callers recorded.", callers);
    section("Callees", "No direct callees recorded.", callees);
    section(
        "Impact (dependents, 2 levels)",
        "No dependent symbols or modules.",
        graph
            .get_impacted_nodes(id, IMPACT_DEPTH)
            .map_err(|error| error.to_string()),
    );
    (rows, neighborhood)
}
