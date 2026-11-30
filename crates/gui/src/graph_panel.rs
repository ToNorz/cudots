//! The code graph explorer: symbol search with callers, callees and impact,
//! shown as a drawn graph or as lists.
//!
//! Queries run on background threads when something changes, never while
//! drawing.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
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
use graph::{
    ChildKind, CodebaseGraph, GraphAnalysis, Node, NodeKind, Scope, ScopeChild, ScopeView,
};

use crate::dots;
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

/// Size range of a directory's or file's dot in the overview map, by how
/// many symbols it holds.
const GROUP_DOT_MIN: f32 = 10.;
const GROUP_DOT_MAX: f32 = 28.;
/// Size range of a symbol's dot, by how many links it has.
const SYMBOL_DOT_MIN: f32 = 6.;
const SYMBOL_DOT_MAX: f32 = 14.;
/// Size of the dotted ring for a place outside the scope.
const OUTSIDE_DOT: f32 = 14.;
/// With places outside the scope, the scope's own children keep to this
/// share of the drawing and the outside places ring them at `OUTSIDE_RADIUS`.
const INSIDE_SHARE: f32 = 0.68;
const OUTSIDE_RADIUS: f32 = 0.46;
/// Dotted arrows: a dash this long, then a gap.
const DOT_DASH: f32 = 3.;
const DOT_GAP: f32 = 4.;
const ZOOM_MIN: f32 = 0.4;
const ZOOM_MAX: f32 = 12.;
const ZOOM_STEP: f32 = 1.4;
/// Height of the tabs and list under the overview drawing.
const OVERVIEW_LIST_HEIGHT: f32 = 150.;
/// Margin around the drawn files, as a fraction of the drawing area.
const OVERVIEW_MARGIN: f32 = 0.04;
/// Layout work budget: pairs of nodes times rounds.
const LAYOUT_BUDGET: usize = 40_000_000;
/// Up to this many nodes every pair pushes apart; above it only near ones do.
const LAYOUT_EXACT_MAX: usize = 400;
const LAYOUT_NEAR_ROUNDS: usize = 150;

/// How the selected symbol's relationships are shown.
#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    /// Every file and the calls between them, with what nothing refers to.
    Overview,
    /// Callers left, the symbol in the middle, callees right, with edges.
    Graph,
    /// Callers, callees and impact as lists.
    List,
}

/// The list under the overview drawing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OverviewTab {
    Unreferenced,
    Files,
    Multi,
    Ambiguous,
    /// The children of the current scope folded into its `More` node.
    Hidden,
}

/// A drag that moves the overview drawing.
#[derive(Clone, Copy)]
struct Drag {
    start: Point<Pixels>,
    last: Point<Pixels>,
}

/// One scope of the overview map, laid out.
struct MapDrawing {
    view: ScopeView,
    /// One per child, as fractions of the drawing area.
    positions: Vec<(f32, f32)>,
    /// Diameter of each child's dot when not hovered.
    sizes: Vec<f32>,
    /// Links of each child inside the scope, in and out.
    incoming: Vec<usize>,
    outgoing: Vec<usize>,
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
    overview: Option<Arc<GraphAnalysis>>,
    overview_tab: OverviewTab,
    /// The directory or file the overview map shows.
    scope: Scope,
    /// Laid-out scopes, by the scope asked for. Cleared when the graph reloads.
    maps: HashMap<Scope, Arc<MapDrawing>>,
    /// Lays out a scope not in `maps` yet.
    map_task: Option<(Scope, Task<()>)>,
    /// Index of the child under the pointer in the overview map.
    hovered_node: Option<usize>,
    /// Zoom of the overview drawing and its offset as a fraction of its size.
    zoom: f32,
    pan: (f32, f32),
    drag: Option<Drag>,
    /// A drag moved far enough that the click ending it should not open a file.
    dragged: bool,
    /// Where the drawing was last painted, to turn pointer positions into
    /// fractions.
    canvas_bounds: Rc<Cell<Bounds<Pixels>>>,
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
    overview_scroll: UniformListScrollHandle,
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
            overview: None,
            overview_tab: OverviewTab::Unreferenced,
            scope: Scope::Root,
            maps: HashMap::new(),
            map_task: None,
            hovered_node: None,
            zoom: 1.,
            pan: (0., 0.),
            drag: None,
            dragged: false,
            canvas_bounds: Rc::new(Cell::new(Bounds::default())),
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
            overview_scroll: UniformListScrollHandle::new(),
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
                    Ok((symbols, analysis)) => {
                        this.error = None;
                        this.symbols = symbols;
                        this.overview = Some(Arc::new(analysis));
                        this.maps.clear();
                        this.map_task = None;
                        this.hovered_node = None;
                        this.ensure_map(cx);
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

    /// `note` is extra text at the right end. In the overview a click opens
    /// the symbol in the explorer instead of only selecting it.
    fn node_row(
        &self,
        id: ElementId,
        node: &Node,
        note: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kind_color = kind_color(&node.kind, cx);
        let theme = cx.theme();
        let palette = *cx.global::<Palette>();
        let in_overview = self.view == View::Overview;
        let selected = !in_overview
            && self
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
            .children(note.map(|note| {
                div()
                    .flex_shrink_0()
                    .text_color(palette.text_dim)
                    .child(note)
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                if in_overview {
                    this.open(clicked.clone(), cx);
                } else {
                    this.select(clicked.clone(), cx);
                }
            }))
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
            Some(DetailRow::Node(node)) => self.node_row(("detail", row).into(), node, None, cx),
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

    /// Shows `node` in the explorer: a symbol as a graph, a file as lists.
    fn open(&mut self, node: Node, cx: &mut Context<Self>) {
        self.view = if node.kind == NodeKind::File {
            View::List
        } else {
            View::Graph
        };
        self.select(node, cx);
    }

    fn overview_len(&self) -> usize {
        let Some(analysis) = &self.overview else {
            return 0;
        };
        match self.overview_tab {
            OverviewTab::Unreferenced => analysis.unreferenced.len(),
            OverviewTab::Files => analysis.unreferenced_files.len(),
            OverviewTab::Multi => analysis.multi_referenced.len(),
            OverviewTab::Ambiguous => analysis.ambiguous.len(),
            OverviewTab::Hidden => self.current_map().map_or(0, |map| map.view.hidden.len()),
        }
    }

    fn overview_row(&self, row: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let analysis = self.overview.as_ref()?;
        let id: ElementId = ("overview", row).into();
        let (node, note) = match self.overview_tab {
            OverviewTab::Unreferenced => (analysis.unreferenced.get(row)?, None),
            OverviewTab::Files => (analysis.unreferenced_files.get(row)?, None),
            OverviewTab::Ambiguous => (analysis.ambiguous.get(row)?, None),
            OverviewTab::Multi => {
                let referenced = analysis.multi_referenced.get(row)?;
                let note = format!(
                    "{} callers in {} files",
                    referenced.callers, referenced.caller_files
                );
                (&referenced.node, Some(note))
            }
            OverviewTab::Hidden => {
                let map = self.current_map()?;
                return Some(self.child_row(id, map.view.hidden.get(row)?, cx));
            }
        };
        Some(self.node_row(id, node, note, cx))
    }

    /// A row for a child of the map that did not fit in the drawing.
    fn child_row(&self, id: ElementId, child: &ScopeChild, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.global::<Palette>();
        let theme = cx.theme();
        let color = child_color(child, cx);
        let clicked = child.clone();
        h_flex()
            .id(id)
            .w_full()
            .h(px(ROW_HEIGHT))
            .items_center()
            .gap_2()
            .px_3()
            .text_xs()
            .cursor_pointer()
            .hover(|style| style.bg(theme.accent))
            .child(dots::dot(7., color))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(palette.text_bright)
                    .child(child.label.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(palette.text_dim)
                    .child(child_summary(child)),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.open_child(clicked.clone(), cx)))
            .into_any_element()
    }

    fn current_map(&self) -> Option<Arc<MapDrawing>> {
        self.maps.get(&self.scope).cloned()
    }

    /// Lays out the current scope in the background unless it is already
    /// laid out or on its way.
    fn ensure_map(&mut self, cx: &mut Context<Self>) {
        let Some(analysis) = self.overview.clone() else {
            return;
        };
        let pending = self
            .map_task
            .as_ref()
            .is_some_and(|(scope, _)| *scope == self.scope);
        if self.maps.contains_key(&self.scope) || pending {
            return;
        }
        let scope = self.scope.clone();
        let asked = scope.clone();
        let query =
            cx.background_spawn(async move { MapDrawing::new(analysis.scope_view(&asked)) });
        let task = cx.spawn(async move |this, cx| {
            let map = Arc::new(query.await);
            this.update(cx, |this, cx| {
                // A collapsed scope is also stored under where it led.
                this.maps.insert(map.view.scope.clone(), map.clone());
                this.maps.insert(scope, map);
                this.map_task = None;
                cx.notify();
            })
            .ok();
        });
        // Replacing the task cancels a layout for a scope left meanwhile.
        self.map_task = Some((self.scope.clone(), task));
    }

    fn set_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        self.scope = scope;
        self.hovered_node = None;
        self.zoom = 1.;
        self.pan = (0., 0.);
        if self.overview_tab == OverviewTab::Hidden {
            self.overview_tab = OverviewTab::Unreferenced;
        }
        self.ensure_map(cx);
        cx.notify();
    }

    /// Goes into a directory or file (inside the scope or outside it), opens a
    /// symbol in the explorer, or lists what `More` or "elsewhere" stand for.
    fn open_child(&mut self, child: ScopeChild, cx: &mut Context<Self>) {
        match (child.kind, child.scope, child.node) {
            (ChildKind::Dir | ChildKind::File | ChildKind::Outside, Some(scope), _) => {
                self.set_scope(scope, cx)
            }
            (ChildKind::Symbol, _, Some(node)) => self.open(node, cx),
            (ChildKind::More | ChildKind::Outside, _, _) => {
                self.overview_tab = OverviewTab::Hidden;
                self.overview_scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            }
            _ => {}
        }
    }

    /// Zooms by `factor` keeping the point under `position` where it is.
    fn zoom_at(&mut self, position: Point<Pixels>, factor: f32, cx: &mut Context<Self>) {
        let bounds = self.canvas_bounds.get();
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        if width <= 0. || height <= 0. {
            return;
        }
        let cursor = (
            f32::from(position.x - bounds.origin.x) / width,
            f32::from(position.y - bounds.origin.y) / height,
        );
        let zoom = (self.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
        // The layout point now under the cursor must stay under it.
        let under = (
            (cursor.0 - 0.5 - self.pan.0) / self.zoom + 0.5,
            (cursor.1 - 0.5 - self.pan.1) / self.zoom + 0.5,
        );
        self.pan = (
            cursor.0 - (under.0 - 0.5) * zoom - 0.5,
            cursor.1 - (under.1 - 0.5) * zoom - 0.5,
        );
        self.zoom = zoom;
        cx.notify();
    }

    fn zoom_center(&mut self, factor: f32, cx: &mut Context<Self>) {
        let bounds = self.canvas_bounds.get();
        self.zoom_at(bounds.center(), factor, cx);
    }

    /// One level of the project as a map: the directories, files or symbols
    /// inside the current scope, with an arrow for the calls between them. A
    /// click goes into a directory or file, or opens a symbol. Below it, what
    /// nothing refers to and what many places do. Scroll zooms, dragging pans.
    fn render_overview(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.global::<Palette>();
        let theme = cx.theme().clone();
        let message = |text: &'static str| {
            div()
                .flex_1()
                .px_3()
                .text_xs()
                .text_color(palette.text_dim)
                .child(text)
                .into_any_element()
        };
        let Some(analysis) = self.overview.clone() else {
            return message(if self.loading {
                "Analyzing the graph..."
            } else {
                "The graph is empty. Re-index to scan the project."
            });
        };
        let Some(map) = self.current_map() else {
            return message("Laying out...");
        };
        let children = &map.view.children;
        let hovered = self.hovered_node;
        let (zoom, pan) = (self.zoom, self.pan);

        let colors = [theme.muted_foreground.opacity(0.6), theme.primary];
        let drawn = map.clone();
        let bounds_out = self.canvas_bounds.clone();
        let lines = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                bounds_out.set(bounds);
                paint_links(window, bounds, &drawn, (zoom, pan), hovered, colors);
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let mut shapes: Vec<AnyElement> = Vec::new();
        for (index, child) in children.iter().enumerate() {
            let (x, y) = screen_position(map.positions[index], zoom, pan);
            if !(-0.05..=1.05).contains(&x) || !(-0.05..=1.05).contains(&y) {
                continue;
            }
            let is_hovered = hovered == Some(index);
            let size = map.sizes[index] + if is_hovered { 4. } else { 0. };
            let outside = child.kind == ChildKind::Outside;
            let ring = if matches!(child.kind, ChildKind::Symbol | ChildKind::Outside) {
                None
            } else if child.unreferenced > 0 {
                Some(theme.danger)
            } else if child.multi_referenced > 0 {
                Some(theme.warning)
            } else {
                None
            };
            let clicked = child.clone();
            shapes.push(
                div()
                    .id(("node", index))
                    .absolute()
                    .left(relative(x))
                    .top(relative(y))
                    .ml(px(-size / 2.))
                    .mt(px(-size / 2.))
                    .size(px(size))
                    .rounded_full()
                    .map(|this| match (outside, ring) {
                        (true, _) => this
                            .border_2()
                            .border_dashed()
                            .border_color(theme.muted_foreground)
                            .bg(palette.card),
                        (false, Some(color)) => this
                            .border_2()
                            .border_color(color)
                            .bg(child_color(child, cx)),
                        (false, None) => this
                            .border_1()
                            .border_color(palette.card)
                            .bg(child_color(child, cx)),
                    })
                    .cursor_pointer()
                    .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                        if *over {
                            this.hovered_node = Some(index);
                        } else if this.hovered_node == Some(index) {
                            this.hovered_node = None;
                        }
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.dragged {
                            this.open_child(clicked.clone(), cx);
                        }
                    }))
                    .into_any_element(),
            );
            let badge = (child.kind != ChildKind::Symbol && child.unreferenced > 0)
                .then(|| format!("{} unused", child.unreferenced));
            shapes.push(
                h_flex()
                    .absolute()
                    .left(relative(x))
                    .top(relative(y))
                    .ml(px(size / 2. + 3.))
                    .mt(px(-8.))
                    .gap_1()
                    .px_1()
                    .rounded_sm()
                    .bg(palette.card.opacity(0.75))
                    .whitespace_nowrap()
                    .text_xs()
                    .text_color(if is_hovered {
                        palette.text_bright
                    } else if outside {
                        palette.text_dim
                    } else {
                        palette.text_main
                    })
                    .child(child.label.clone())
                    .children(badge.map(|badge| div().text_color(theme.danger).child(badge)))
                    .into_any_element(),
            );
        }

        let outside_count = children
            .iter()
            .filter(|c| c.kind == ChildKind::Outside)
            .count();
        let summary = format!(
            "{} items, {} outside, {} links{}",
            children.len() - outside_count,
            outside_count,
            map.view.links.len(),
            if map.view.hidden.is_empty() {
                String::new()
            } else {
                format!(", {} folded into \"more\"", map.view.hidden.len())
            }
        );
        let hover_line = match hovered.and_then(|index| children.get(index).map(|c| (index, c))) {
            Some((_, child)) if child.kind == ChildKind::Outside => {
                let mut text = format!("outside: {} · {}", child.label, child_summary(child));
                if child.scope.is_none() {
                    text.push_str(" · click to list them");
                } else if !child.examples.is_empty() {
                    text.push_str(&format!(" · e.g. {}", child.examples.join(", ")));
                }
                text
            }
            Some((index, child)) => {
                let what = match (&child.node, child.kind) {
                    (Some(node), ChildKind::Symbol) => {
                        format!("{} {} · {}", node.kind, node.name, location(node))
                    }
                    _ => format!("{} · {}", child.label, child_summary(child)),
                };
                format!(
                    "{what} · here: calls {}, called by {} · outside: calls {}, called {} times",
                    map.outgoing[index], map.incoming[index], child.outside_out, child.outside_in
                )
            }
            None if children.is_empty() => "Nothing here.".to_string(),
            None => "Click to go in or open, scroll to zoom, drag to move.".to_string(),
        };
        let legend_item = |color: Hsla, label: &'static str| {
            h_flex()
                .items_center()
                .gap_1()
                .child(dots::dot(7., color))
                .child(label)
        };

        // Breadcrumbs: every level from the project down to this one.
        let trail = map.view.scope.trail();
        let last = trail.len() - 1;
        let mut crumbs = h_flex().flex_shrink_0().items_center().gap_0p5();
        for (depth, (scope, name)) in trail.into_iter().enumerate() {
            if depth > 0 {
                crumbs = crumbs.child(div().text_xs().text_color(palette.text_dim).child("/"));
            }
            crumbs = crumbs.child(
                Button::new(("crumb", depth))
                    .ghost()
                    .xsmall()
                    .label(name)
                    .selected(depth == last)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_scope(scope.clone(), cx))),
            );
        }

        let tab = |id: &'static str, label: String, tab: OverviewTab| {
            Button::new(id)
                .ghost()
                .xsmall()
                .label(label)
                .selected(self.overview_tab == tab)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.overview_tab = tab;
                    this.overview_scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }))
        };
        let mut tabs = h_flex()
            .flex_shrink_0()
            .flex_wrap()
            .px_3()
            .gap_1()
            .child(tab(
                "tab-unreferenced",
                format!("Unreferenced ({})", analysis.unreferenced.len()),
                OverviewTab::Unreferenced,
            ))
            .child(tab(
                "tab-files",
                format!("Files ({})", analysis.unreferenced_files.len()),
                OverviewTab::Files,
            ))
            .child(tab(
                "tab-multi",
                format!("Multi-referenced ({})", analysis.multi_referenced.len()),
                OverviewTab::Multi,
            ))
            .child(tab(
                "tab-ambiguous",
                format!("Unclear ({})", analysis.ambiguous.len()),
                OverviewTab::Ambiguous,
            ));
        if !map.view.hidden.is_empty() {
            tabs = tabs.child(tab(
                "tab-hidden",
                format!("More here ({})", map.view.hidden.len()),
                OverviewTab::Hidden,
            ));
        }

        let count = self.overview_len();
        let list = if count == 0 {
            div()
                .flex_1()
                .px_3()
                .py_1()
                .text_xs()
                .text_color(palette.text_dim)
                .child("Nothing here.")
                .into_any_element()
        } else {
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    uniform_list(
                        "overview-rows",
                        count,
                        cx.processor(|this, range: Range<usize>, _, cx| {
                            range
                                .filter_map(|row| this.overview_row(row, cx))
                                .collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(&self.overview_scroll)
                    .size_full(),
                )
                .vertical_scrollbar(&self.overview_scroll)
                .into_any_element()
        };

        let zoom_button = |id: &'static str, label: &'static str, factor: Option<f32>| {
            Button::new(id)
                .ghost()
                .xsmall()
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| match factor {
                    Some(factor) => this.zoom_center(factor, cx),
                    None => {
                        this.zoom = 1.;
                        this.pan = (0., 0.);
                        cx.notify();
                    }
                }))
        };

        let legend = h_flex()
            .flex_shrink_0()
            .flex_wrap()
            .px_3()
            .gap_x_3()
            .text_xs()
            .text_color(palette.text_dim)
            .child(legend_item(theme.primary, "directory"))
            .child(legend_item(theme.info, "file"))
            .child(legend_item(kind_color(&NodeKind::Function, cx), "function"))
            .child(legend_item(kind_color(&NodeKind::Struct, cx), "struct"))
            .child(legend_item(theme.danger, "unreferenced"))
            .child(legend_item(theme.warning, "multi-referenced"))
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .size(px(9.))
                            .rounded_full()
                            .border_1()
                            .border_dashed()
                            .border_color(theme.muted_foreground),
                    )
                    .child("outside, dotted"),
            );

        v_flex()
            .flex_1()
            .min_h_0()
            .gap_1()
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_1()
                    .px_3()
                    .child(crumbs)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(palette.text_dim)
                            .child(summary),
                    )
                    .child(zoom_button("zoom-out", "-", Some(1. / ZOOM_STEP)))
                    .child(zoom_button("zoom-in", "+", Some(ZOOM_STEP)))
                    .child(zoom_button("zoom-fit", "Fit", None)),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .mx_3()
                    .overflow_hidden()
                    .rounded_md()
                    .border_1()
                    .border_color(palette.border_muted)
                    .child(lines)
                    .children(shapes)
                    .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                        let lift = f32::from(event.delta.pixel_delta(px(16.)).y);
                        this.zoom_at(event.position, (1. + lift / 200.).clamp(0.5, 2.), cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, _| {
                            this.dragged = false;
                            this.drag = Some(Drag {
                                start: event.position,
                                last: event.position,
                            });
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        let Some(drag) = this.drag else {
                            return;
                        };
                        if event.pressed_button != Some(MouseButton::Left) {
                            this.drag = None;
                            return;
                        }
                        let bounds = this.canvas_bounds.get();
                        let (width, height) =
                            (f32::from(bounds.size.width), f32::from(bounds.size.height));
                        if width > 0. && height > 0. {
                            this.pan.0 += f32::from(event.position.x - drag.last.x) / width;
                            this.pan.1 += f32::from(event.position.y - drag.last.y) / height;
                        }
                        let from_start = event.position - drag.start;
                        if f32::from(from_start.x).abs() + f32::from(from_start.y).abs() > 4. {
                            this.dragged = true;
                        }
                        this.drag = Some(Drag {
                            last: event.position,
                            ..drag
                        });
                        cx.notify();
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseUpEvent, _, _| this.drag = None),
                    ),
            )
            .child(legend)
            .child(
                div()
                    .flex_shrink_0()
                    .px_3()
                    .truncate()
                    .text_xs()
                    .text_color(palette.text_main)
                    .child(hover_line),
            )
            .child(
                v_flex()
                    .flex_shrink_0()
                    .h(px(OVERVIEW_LIST_HEIGHT))
                    .child(tabs)
                    .child(list),
            )
            .into_any_element()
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
        let explorer = self.view != View::Overview;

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
                        Button::new("view-overview")
                            .ghost()
                            .xsmall()
                            .label("Overview")
                            .selected(self.view == View::Overview)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.view = View::Overview;
                                this.ensure_map(cx);
                                cx.notify();
                            })),
                    )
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
            .when(explorer, |this| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .px_3()
                        .pb_2()
                        .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(false, cx)))
                        .capture_action(
                            cx.listener(|this, _: &MoveDown, _, cx| this.step(true, cx)),
                        )
                        .child(Input::new(&self.search).small().cleanable(true)),
                )
            })
            .children(self.error.clone().map(|error| {
                div()
                    .px_3()
                    .pb_2()
                    .text_xs()
                    .text_color(theme.danger)
                    .child(error)
            }))
            .when(!explorer, |this| this.child(self.render_overview(cx)))
            .when(explorer, |this| {
                this.child(if count == 0 {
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
                                            Some(this.node_row(
                                                ("symbol", row).into(),
                                                node,
                                                None,
                                                cx,
                                            ))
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
            })
            .children(self.selected.as_ref().filter(|_| explorer).map(|node| {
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

fn load_symbols(graph: &Arc<CodebaseGraph>) -> Result<(Symbols, GraphAnalysis), String> {
    let nodes = graph
        .get_all_nodes(NODE_LIMIT)
        .map_err(|error| format!("Could not read the graph: {error}"))?;
    let lower = nodes
        .iter()
        .map(|node| (node.name.to_lowercase(), node.path.to_lowercase()))
        .collect();
    let analysis = graph
        .analyze(NODE_LIMIT)
        .map_err(|error| format!("Could not analyze the graph: {error}"))?;
    Ok((Symbols { nodes, lower }, analysis))
}

impl MapDrawing {
    fn new(view: ScopeView) -> Self {
        let count = view.children.len();
        let (mut incoming, mut outgoing) = (vec![0; count], vec![0; count]);
        for link in &view.links {
            outgoing[link.from] += 1;
            incoming[link.to] += 1;
        }
        let sizes = view
            .children
            .iter()
            .enumerate()
            .map(|(index, child)| child_size(child, incoming[index] + outgoing[index]))
            .collect();
        let positions = place_children(&view);
        Self {
            view,
            positions,
            sizes,
            incoming,
            outgoing,
        }
    }
}

/// Lays out the scope's own children with `layout`, in the middle when there
/// are places outside, and puts each outside place on a ring around them, on
/// the side of the children it is linked to.
fn place_children(view: &ScopeView) -> Vec<(f32, f32)> {
    let is_outside = |c: &ScopeChild| c.kind == ChildKind::Outside;
    let inside: Vec<usize> = (0..view.children.len())
        .filter(|&i| !is_outside(&view.children[i]))
        .collect();
    let outside: Vec<usize> = (0..view.children.len())
        .filter(|&i| is_outside(&view.children[i]))
        .collect();
    let mut local = vec![usize::MAX; view.children.len()];
    for (k, &i) in inside.iter().enumerate() {
        local[i] = k;
    }
    let pairs: Vec<(usize, usize)> = view
        .links
        .iter()
        .filter(|l| local[l.from] != usize::MAX && local[l.to] != usize::MAX)
        .map(|l| (local[l.from], local[l.to]))
        .collect();
    let inner = layout(inside.len(), &pairs);

    let mut positions = vec![(0.5, 0.5); view.children.len()];
    let share = if outside.is_empty() { 1. } else { INSIDE_SHARE };
    for (k, &i) in inside.iter().enumerate() {
        let (x, y) = inner[k];
        positions[i] = (0.5 + (x - 0.5) * share, 0.5 + (y - 0.5) * share);
    }
    if outside.is_empty() {
        return positions;
    }

    // Aim each outside place at the weighted middle of what it links to.
    let mut angles: Vec<(f32, usize)> = outside
        .iter()
        .enumerate()
        .map(|(k, &o)| {
            let (mut sx, mut sy) = (0., 0.);
            for link in &view.links {
                let other = match (link.from == o, link.to == o) {
                    (true, _) => link.to,
                    (_, true) => link.from,
                    _ => continue,
                };
                let weight = link.count as f32;
                sx += (positions[other].0 - 0.5) * weight;
                sy += (positions[other].1 - 0.5) * weight;
            }
            let angle = if sx.abs() + sy.abs() < 1e-4 {
                k as f32 / outside.len() as f32 * std::f32::consts::TAU
            } else {
                sy.atan2(sx)
            };
            (angle, o)
        })
        .collect();
    // Keep places on the ring from landing on each other.
    angles.sort_by(|a, b| a.0.total_cmp(&b.0));
    let gap = (std::f32::consts::TAU / angles.len() as f32).min(0.45) * 0.9;
    for k in 1..angles.len() {
        angles[k].0 = angles[k].0.max(angles[k - 1].0 + gap);
    }
    for (angle, o) in angles {
        positions[o] = (
            0.5 + OUTSIDE_RADIUS * angle.cos(),
            0.5 + OUTSIDE_RADIUS * angle.sin(),
        );
    }
    positions
}

/// Places nodes with a force-directed layout: nodes push each other apart,
/// links pull nodes together, and a weak pull toward the middle keeps
/// unconnected nodes from drifting away. Returns fractions in `0..=1`.
///
/// Up to `LAYOUT_EXACT_MAX` nodes every pair pushes; beyond that only nodes
/// within a few spacings of each other do, found with a grid, so a thousand
/// nodes still lay out in well under a second.
fn layout(count: usize, links: &[(usize, usize)]) -> Vec<(f32, f32)> {
    if count == 0 {
        return Vec::new();
    }
    let n = count as f32;
    // Start on a spiral so the result is the same every time.
    let mut pos: Vec<(f32, f32)> = (0..count)
        .map(|i| {
            let angle = i as f32 * 2.399_963;
            let radius = 0.45 * ((i as f32 + 0.5) / n).sqrt();
            (0.5 + radius * angle.cos(), 0.5 + radius * angle.sin())
        })
        .collect();
    let k = (1. / n).sqrt();
    let exact = count <= LAYOUT_EXACT_MAX;
    let rounds = if exact {
        (LAYOUT_BUDGET / (count * count)).clamp(8, 300)
    } else {
        LAYOUT_NEAR_ROUNDS
    };
    let reach = 4. * k;
    let mut temperature = 0.1_f32;
    let cooling = temperature / rounds as f32;
    for _ in 0..rounds {
        let mut shift = vec![(0_f32, 0_f32); count];
        let push = |a: usize, b: usize, shift: &mut Vec<(f32, f32)>| {
            let (dx, dy) = (pos[a].0 - pos[b].0, pos[a].1 - pos[b].1);
            let squared = (dx * dx + dy * dy).max(1e-6);
            let force = k * k / squared;
            shift[a].0 += dx * force;
            shift[a].1 += dy * force;
            shift[b].0 -= dx * force;
            shift[b].1 -= dy * force;
        };
        if exact {
            for a in 0..count {
                for b in (a + 1)..count {
                    push(a, b, &mut shift);
                }
            }
        } else {
            let cell = |p: (f32, f32)| ((p.0 / reach).floor() as i32, (p.1 / reach).floor() as i32);
            let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
            for (index, &p) in pos.iter().enumerate() {
                grid.entry(cell(p)).or_default().push(index);
            }
            for a in 0..count {
                let (cx, cy) = cell(pos[a]);
                for gx in cx - 1..=cx + 1 {
                    for gy in cy - 1..=cy + 1 {
                        let Some(members) = grid.get(&(gx, gy)) else {
                            continue;
                        };
                        for &b in members.iter().filter(|&&b| b > a) {
                            let (dx, dy) = (pos[a].0 - pos[b].0, pos[a].1 - pos[b].1);
                            if dx * dx + dy * dy < reach * reach {
                                push(a, b, &mut shift);
                            }
                        }
                    }
                }
            }
        }
        for &(from, to) in links {
            let (dx, dy) = (pos[from].0 - pos[to].0, pos[from].1 - pos[to].1);
            let pull = (dx * dx + dy * dy).sqrt() / k;
            shift[from].0 -= dx * pull;
            shift[from].1 -= dy * pull;
            shift[to].0 += dx * pull;
            shift[to].1 += dy * pull;
        }
        for (p, s) in pos.iter_mut().zip(&mut shift) {
            s.0 -= (p.0 - 0.5) * 2. * k;
            s.1 -= (p.1 - 0.5) * 2. * k;
            let length = (s.0 * s.0 + s.1 * s.1).sqrt().max(1e-6);
            let step = length.min(temperature) / length;
            p.0 += s.0 * step;
            p.1 += s.1 * step;
        }
        temperature -= cooling;
    }

    // Stretch to fill the drawing area.
    let (mut min, mut max) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
    for p in &pos {
        min = (min.0.min(p.0), min.1.min(p.1));
        max = (max.0.max(p.0), max.1.max(p.1));
    }
    let fit = |value: f32, low: f32, high: f32| {
        let span = high - low;
        if span < 1e-6 {
            0.5
        } else {
            OVERVIEW_MARGIN + (value - low) / span * (1. - 2. * OVERVIEW_MARGIN)
        }
    };
    pos.iter()
        .map(|p| (fit(p.0, min.0, max.0), fit(p.1, min.1, max.1)))
        .collect()
}

/// Diameter of a child's dot: directories and files by how many symbols they
/// hold, symbols by how many links they have.
fn child_size(child: &ScopeChild, degree: usize) -> f32 {
    match child.kind {
        ChildKind::Symbol => (SYMBOL_DOT_MIN + (degree as f32).sqrt() * 2.).min(SYMBOL_DOT_MAX),
        ChildKind::Outside => OUTSIDE_DOT,
        _ => (GROUP_DOT_MIN + (child.symbols as f32).sqrt() * 1.5).min(GROUP_DOT_MAX),
    }
}

/// Where a layout position lands after zooming around the middle and panning.
fn screen_position(position: (f32, f32), zoom: f32, pan: (f32, f32)) -> (f32, f32) {
    (
        (position.0 - 0.5) * zoom + 0.5 + pan.0,
        (position.1 - 0.5) * zoom + 0.5 + pan.1,
    )
}

/// Adds an arrow from `from` to the edge of the dot of `radius` at `to`,
/// with a dotted shaft when `dotted` is set. Returns whether anything was
/// added.
fn add_arrow(
    path: &mut PathBuilder,
    from: Point<Pixels>,
    to: Point<Pixels>,
    radius: f32,
    dotted: bool,
) -> bool {
    let (dx, dy) = (f32::from(to.x - from.x), f32::from(to.y - from.y));
    let length = (dx * dx + dy * dy).sqrt();
    if length < radius * 2. + 4. {
        return false;
    }
    let (ux, uy) = (dx / length, dy / length);
    let shaft = length - radius - 2.;
    let along = |distance: f32| point(from.x + px(ux * distance), from.y + px(uy * distance));
    let tip = along(shaft);
    if dotted {
        let mut start = 0.;
        while start < shaft {
            path.move_to(along(start));
            path.line_to(along((start + DOT_DASH).min(shaft)));
            start += DOT_DASH + DOT_GAP;
        }
    } else {
        path.move_to(from);
        path.line_to(tip);
    }
    // Two short strokes back from the tip, 25 degrees either side.
    for side in [0.436_f32, -0.436] {
        let (sin, cos) = side.sin_cos();
        let (bx, by) = (-(ux * cos - uy * sin), -(ux * sin + uy * cos));
        path.move_to(tip);
        path.line_to(point(tip.x + px(bx * 8.), tip.y + px(by * 8.)));
    }
    true
}

/// A path that is painted only if something was added to it.
struct Batch {
    path: PathBuilder,
    used: bool,
    color: Hsla,
}

impl Batch {
    fn new(width: f32, color: Hsla) -> Self {
        Self {
            path: PathBuilder::stroke(px(width)),
            used: false,
            color,
        }
    }

    fn paint(self, window: &mut Window) {
        if let (true, Ok(path)) = (self.used, self.path.build()) {
            window.paint_path(path, self.color);
        }
    }
}

/// Draws every link of `map` in a few batched paths, not one per link: arrows
/// thicker for more calls, dotted when they lead outside the scope, and the
/// links of the hovered child on top in the accent color.
fn paint_links(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    map: &MapDrawing,
    view: (f32, (f32, f32)),
    hovered: Option<usize>,
    colors: [Hsla; 2],
) {
    let [call_color, active_color] = colors;
    let (zoom, pan) = view;
    let mut calls = [
        Batch::new(1.5, call_color),
        Batch::new(2.5, call_color),
        Batch::new(3.5, call_color),
    ];
    let mut dotted = [
        Batch::new(1.5, call_color),
        Batch::new(2.5, call_color),
        Batch::new(3.5, call_color),
    ];
    let mut active = Batch::new(2.5, active_color);
    let mut active_dotted = Batch::new(2.5, active_color);
    let crosses = |link: &graph::ScopeLink| {
        [link.from, link.to]
            .iter()
            .any(|&c| map.view.children[c].kind == ChildKind::Outside)
    };
    let pixel = |child: usize| {
        let (x, y) = screen_position(map.positions[child], zoom, pan);
        point(
            bounds.origin.x + bounds.size.width * x,
            bounds.origin.y + bounds.size.height * y,
        )
    };

    for link in &map.view.links {
        let touches = hovered.is_some_and(|child| link.from == child || link.to == child);
        let grow = if hovered == Some(link.to) { 4. } else { 0. };
        let radius = (map.sizes[link.to] + grow) / 2.;
        let outside = crosses(link);
        let width = match link.count {
            0..=2 => 0,
            3..=9 => 1,
            _ => 2,
        };
        let batch = match (touches, outside) {
            (true, false) => &mut active,
            (true, true) => &mut active_dotted,
            (false, false) => &mut calls[width],
            (false, true) => &mut dotted[width],
        };
        batch.used |= add_arrow(
            &mut batch.path,
            pixel(link.from),
            pixel(link.to),
            radius,
            outside,
        );
    }
    for batch in calls.into_iter().chain(dotted) {
        batch.paint(window);
    }
    active.paint(window);
    active_dotted.paint(window);
}

/// Directories, files and `More` by what they are; a symbol red when nothing
/// refers to it, amber when many places do, otherwise by its kind.
fn child_color(child: &ScopeChild, cx: &App) -> Hsla {
    let theme = cx.theme();
    match (child.kind, &child.node) {
        (ChildKind::Dir, _) => theme.primary,
        (ChildKind::File, _) => theme.info,
        (ChildKind::Symbol, _) if child.unreferenced > 0 => theme.danger,
        (ChildKind::Symbol, _) if child.multi_referenced > 0 => theme.warning,
        (ChildKind::Symbol, Some(node)) => kind_color(&node.kind, cx),
        _ => theme.muted_foreground,
    }
}

/// E.g. "12 symbols, 2 unreferenced, 1 multi-referenced", or for a place
/// outside the scope, how many calls go each way.
fn child_summary(child: &ScopeChild) -> String {
    if child.kind == ChildKind::Outside {
        return format!(
            "called {} times from here, calls in {} times",
            child.outside_in, child.outside_out
        );
    }
    let mut text = format!("{} symbols", child.symbols);
    if child.unreferenced > 0 {
        text.push_str(&format!(", {} unreferenced", child.unreferenced));
    }
    if child.multi_referenced > 0 {
        text.push_str(&format!(", {} multi-referenced", child.multi_referenced));
    }
    text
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

#[cfg(test)]
mod tests {
    use super::{layout, place_children, INSIDE_SHARE, OUTSIDE_RADIUS};
    use graph::{analyze, ChildKind, Edge, EdgeKind, Node, NodeKind, Scope};

    /// 60 files of 17 symbols each, every symbol linked to its file and to a
    /// few symbols elsewhere: about the size of this project's own graph.
    fn clustered(files: usize, per_file: usize) -> (usize, Vec<(usize, usize)>) {
        let count = files * (per_file + 1);
        let mut links = Vec::new();
        for file in 0..files {
            let hub = file * (per_file + 1);
            for symbol in 1..=per_file {
                links.push((hub, hub + symbol));
                let other = (hub + symbol * 37 + 11) % count;
                links.push((hub + symbol, other));
            }
        }
        (count, links)
    }

    #[test]
    fn layout_of_a_thousand_nodes_is_fast_and_spread_out() {
        let (count, links) = clustered(60, 17);
        let started = std::time::Instant::now();
        let positions = layout(count, &links);
        assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());

        assert_eq!(positions.len(), count);
        assert!(positions
            .iter()
            .all(|&(x, y)| (0. ..=1.).contains(&x) && (0. ..=1.).contains(&y)));
        // Nodes should not pile up: few pairs closer than a thousandth.
        let close = positions
            .iter()
            .enumerate()
            .flat_map(|(a, p)| positions[a + 1..].iter().map(move |q| (p, q)))
            .filter(|(p, q)| (p.0 - q.0).hypot(p.1 - q.1) < 0.001)
            .count();
        assert!(close < count / 10, "{close} overlapping pairs");
    }

    #[test]
    fn layout_handles_tiny_graphs() {
        assert!(layout(0, &[]).is_empty());
        assert_eq!(layout(1, &[]), vec![(0.5, 0.5)]);
        assert_eq!(layout(2, &[(0, 1)]).len(), 2);
    }

    fn node(id: &str, kind: NodeKind, path: &str) -> Node {
        Node {
            id: id.to_string(),
            kind,
            name: id.rsplit(':').next().unwrap().to_string(),
            path: path.to_string(),
            start_line: Some(1),
            end_line: Some(1),
            metadata: None,
        }
    }

    fn call(from: &str, to: &str) -> Edge {
        Edge {
            source_id: from.to_string(),
            target_id: to.to_string(),
            kind: EdgeKind::Calls,
            provenance: "Resolved".to_string(),
            confidence: 1.,
        }
    }

    #[test]
    fn outside_places_ring_the_scope() {
        let nodes = vec![
            node("app/a.rs", NodeKind::File, "app/a.rs"),
            node("app/a.rs:run", NodeKind::Function, "app/a.rs"),
            node("app/b.rs", NodeKind::File, "app/b.rs"),
            node("app/b.rs:help", NodeKind::Function, "app/b.rs"),
            node("lib/c.rs", NodeKind::File, "lib/c.rs"),
            node("lib/c.rs:util", NodeKind::Function, "lib/c.rs"),
            node("cli/d.rs", NodeKind::File, "cli/d.rs"),
            node("cli/d.rs:main", NodeKind::Function, "cli/d.rs"),
        ];
        let edges = vec![
            call("app/a.rs:run", "app/b.rs:help"),
            call("app/b.rs:help", "lib/c.rs:util"),
            call("cli/d.rs:main", "app/a.rs:run"),
        ];
        let view = analyze(&nodes, &edges).scope_view(&Scope::Dir("app".to_string()));
        let positions = place_children(&view);

        let distance = |(x, y): (f32, f32)| (x - 0.5).hypot(y - 0.5);
        for (child, &position) in view.children.iter().zip(&positions) {
            if child.kind == ChildKind::Outside {
                assert!((distance(position) - OUTSIDE_RADIUS).abs() < 1e-4);
            } else {
                assert!(distance(position) <= 0.5 * INSIDE_SHARE * 2f32.sqrt() + 1e-4);
            }
        }
        let outside = view
            .children
            .iter()
            .filter(|c| c.kind == ChildKind::Outside)
            .count();
        assert_eq!(outside, 2);
    }
}
