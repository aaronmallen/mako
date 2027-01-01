//! The containers, apps and open ports of every host.

use std::{
  cmp::Reverse,
  collections::{BTreeSet, HashMap, HashSet},
  sync::Arc,
};

use gpui_kit::{
  AnyElement, App, AppContext, ClickEvent, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement,
  IntoElement, ParentElement, Rgba, Role, SharedString, Stateful, StatefulInteractiveElement, Styled, TestSupportExt,
  Toggled, Window,
  component::input::{Input, InputState},
  div, list,
  prelude::FluentBuilder,
  px, relative,
};
use mako_config::{Clock, SourceType};
use mako_model::{Container, Look, Part, Port, Reach};
use mako_monitor::{Agent, HostState, Status};
use mako_sources::{Error, Stop};

use super::{Screen, agent_update::is_refused};
use crate::{
  app::Mako,
  format,
  long_page::{self, LongPage},
  palette::Palette,
  scroll,
  ui::icon::{MEDIUM, dot},
  widget::{button, heading, link, panel},
};

/// What the README says about an agent that may read Docker.
const DOCKER_PAGE: &str = "https://aaronmallen.dev/aaron/mako#docker-access";
/// How many rows of a host show before the user asks for all.
const FEW: usize = 8;
/// The width of a window from which a row has three columns.
const THREE_COLUMNS: f32 = 760.0;

/// What runs on every host, kept for as long as no look at it changes.
#[derive(Default)]
struct Inventories {
  /// The things of all hosts in the order that the user picked, and what they are made of.
  all: Option<(Order, Vec<Things>, Things)>,
  /// By the name of the host, with the look that they are from.
  hosts: HashMap<String, (Arc<Look>, Things)>,
}

impl Inventories {
  /// Sorts what is new, and drops what is gone.
  fn follow(&mut self, hosts: &[HostState], order: Order) {
    let mut old = std::mem::take(&mut self.hosts);
    let mut parts = Vec::new();
    for host in hosts {
      let Some(look) = host.look() else { continue };
      let name = host.host().name();
      let made = old
        .remove(name)
        .filter(|(made, _)| Arc::ptr_eq(made, look))
        .unwrap_or_else(|| (look.clone(), Arc::new(things(name, look))));
      parts.push(made.1.clone());
      self.hosts.insert(name.clone(), made);
    }
    if order == Order::Host {
      self.all = None;
      return;
    }
    let is_same = self.all.as_ref().is_some_and(|(made, from, _)| {
      *made == order && from.len() == parts.len() && from.iter().zip(&parts).all(|(old, new)| Arc::ptr_eq(old, new))
    });
    if is_same {
      return;
    }
    let mut all: Vec<Arc<Thing>> = parts.iter().flat_map(|things| things.iter().cloned()).collect();
    if order == Order::Name {
      // A port with no known program comes last.
      all.sort_by_cached_key(|thing| (thing.name.is_empty(), thing.name.to_lowercase()));
    } else {
      all.sort_by_key(|thing| thing.ports.first().map_or((true, 0), |(port, ..)| (false, *port)));
    }
    self.all = Some((order, parts, Arc::new(all)));
  }

  fn of(&self, host: &str) -> &[Arc<Thing>] {
    self.hosts.get(host).map_or(&[], |(_, things)| things)
  }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Kind {
  App,
  Container,
  Port,
}

/// Why a host gives less than all.
struct Less {
  /// Whether nothing of it can be searched.
  is_blind: bool,
  /// Whether an agent lacks access to Docker.
  lacks_docker: bool,
  why: String,
}

pub struct Lookup {
  /// The row that the keyboard is on.
  current: Option<String>,
  find: Entity<InputState>,
  inventories: Inventories,
  is_less_open: bool,
  /// The one host that shows, when the user came from its docs.
  only: Option<String>,
  /// The hosts whose whole list shows.
  open: HashSet<SharedString>,
  order: Order,
  page: LongPage<Row>,
  row_focus: FocusHandle,
  show: Show,
  shown: Shown,
}

impl Lookup {
  pub fn new(window: &mut Window, cx: &mut Context<Mako>) -> Self {
    let find = cx.new(|cx| InputState::new(window, cx).placeholder("A name, an image, a port number or a host"));
    cx.observe(&find, |_, _, cx| cx.notify()).detach();
    Self {
      current: None,
      find,
      inventories: Inventories::default(),
      is_less_open: false,
      only: None,
      open: HashSet::new(),
      order: Order::Host,
      page: LongPage::new(cx),
      row_focus: cx.focus_handle().tab_index(0).tab_stop(true),
      show: Show::All,
      shown: Shown::default(),
    }
  }

  /// Empties the search. It returns whether there was one.
  pub fn clear(&self, window: &mut Window, cx: &mut App) -> bool {
    let has_words = !self.find.read(cx).value().is_empty();
    if has_words {
      self.find.update(cx, |find, cx| find.set_value("", window, cx));
    }
    has_words
  }

  pub fn is_typing(&self, window: &Window, cx: &App) -> bool {
    self.find.focus_handle(cx).is_focused(window)
  }

  /// Turns to all hosts, or to one, with the keyboard in the search.
  pub fn open(&mut self, only: Option<String>, window: &mut Window, cx: &mut App) {
    self.current = None;
    self.is_less_open = false;
    self.only = only;
    self.open.clear();
    self.clear(window, cx);
    self.search(window, cx);
  }

  pub fn scroll_by(&self, distance: gpui_kit::Pixels) {
    self.page.state().scroll_by(distance);
  }

  pub fn search(&self, window: &mut Window, cx: &mut App) {
    self.page.reset();
    self.find.update(cx, |find, cx| find.focus(window, cx));
  }

  /// Moves the keyboard to the next row, or to the one before.
  pub fn step(&mut self, by: isize, window: &mut Window, cx: &mut App) {
    let rows = self.page.rows().iter().enumerate();
    let things: Vec<(usize, String)> = rows
      .filter_map(|(at, row)| match row {
        Row::Thing(thing, _) => Some((at, thing.key())),
        _ => None,
      })
      .collect();
    let now = things.iter().position(|(_, key)| Some(key) == self.current.as_ref());
    let next = match now {
      Some(now) if self.row_focus.is_focused(window) => now.checked_add_signed(by),
      Some(now) if by > 0 => Some(now),
      _ => (by > 0).then_some(0),
    };
    let Some(next) = next else {
      // Above the first row is the search.
      return self.search(window, cx);
    };
    if let Some((row, key)) = things.get(next) {
      self.current = Some(key.clone());
      self.page.state().scroll_to_reveal_item(row + 1);
      window.focus(&self.row_focus, cx);
    }
  }

  #[cfg(test)]
  pub fn current(&self) -> Option<String> {
    self.current.clone()
  }

  #[cfg(test)]
  pub const fn state(&self) -> &gpui_kit::ListState {
    self.page.state()
  }
}

impl Mako {
  /// Opens the screen, for one host when the user comes from its docs.
  pub(crate) fn open_lookup(&mut self, only: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
    self.go(Screen::Lookup, window, cx);
    if self.screen == Screen::Lookup {
      self.lookup.open(only, window, cx);
      cx.notify();
    }
  }

  pub(crate) fn press_on_lookup(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
    match key {
      "/" | "f" => self.lookup.search(window, cx),
      "down" => self.lookup.step(1, window, cx),
      "up" => self.lookup.step(-1, window, cx),
      _ => return false,
    }
    true
  }

  pub(crate) fn render_lookup(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
    let query = self.lookup.find.read(cx).value().trim().to_owned();
    let only = self.lookup.only.clone();
    // A host that was renamed or removed narrows nothing.
    if only.is_some_and(|only| !self.hosts.iter().any(|host| *host.host().name() == only)) {
      self.lookup.only = None;
    }
    self.lookup.inventories.follow(&self.hosts, self.lookup.order);
    let (rows, shown) = self.lookup_rows(&query);
    let is_there = |key: &String| {
      rows
        .iter()
        .any(|row| matches!(row, Row::Thing(thing, _) if thing.key() == *key))
    };
    if !self.lookup.current.as_ref().is_some_and(is_there) {
      let first = rows.iter().find_map(|row| match row {
        Row::Thing(thing, _) => Some(thing.key()),
        _ => None,
      });
      self.lookup.current = first;
    }
    self.lookup.page.size_for(window, &self.fonts, self.palette.face.custom);
    self.lookup.page.set_rows(rows);
    self.lookup.shown = shown;
    let is_wide = window.viewport_size().width >= px(THREE_COLUMNS * self.width_scale());
    let draw = cx.processor(move |this, index: usize, _, cx| this.lookup_item(index, is_wide, cx));
    let state = self.lookup.page.state();
    div()
      .relative()
      .size_full()
      .child(list(state.clone(), draw).size_full())
      .child(scroll::page(state))
      .into_any_element()
  }

  fn lookup_head(&self, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let lookup = &self.lookup;
    let shown = &lookup.shown;
    let has_words = !lookup.find.read(cx).value().is_empty();
    let shows = [
      ("All", Show::All),
      ("Containers and apps", Show::Things),
      ("Ports", Show::Ports),
    ]
    .map(|(label, show)| {
      pill(label, lookup.show == show, palette)
        .on_click(cx.listener(move |this, _, _, cx| {
          this.lookup.show = show;
          cx.notify();
        }))
        .test_support()
    });
    let orders = [
      ("By host", Order::Host),
      ("By name", Order::Name),
      ("By port", Order::Port),
    ]
    .map(|(label, order)| {
      pill(label, lookup.order == order, palette)
        .on_click(cx.listener(move |this, _, _, cx| {
          this.lookup.order = order;
          cx.notify();
        }))
        .test_support()
    });
    let group = |id: &'static str, label: &'static str| {
      div()
        .id(id)
        .aria_label(label)
        .flex()
        .flex_wrap()
        .gap(px(8.0))
        .items_center()
        .role(Role::Group)
    };
    let line = |id: &'static str, text: String| {
      div()
        .id(id)
        .aria_label(text.clone())
        .line_height(relative(1.4))
        .px(px(20.0))
        .role(Role::Status)
        .text_color(palette.muted)
        .child(text)
        .test_support()
    };
    let has_hosts = !self.hosts.is_empty();
    div()
      .flex()
      .flex_col()
      .gap(px(10.0))
      .pb(px(4.0))
      .child(
        div()
          .border_b_2()
          .border_color(palette.grid)
          .flex()
          .flex_wrap()
          .gap(px(12.0))
          .items_center()
          .px(px(20.0))
          .py(px(12.0))
          .child(
            div()
              .bg(palette.ground)
              .border_2()
              .border_color(palette.line)
              .flex_1()
              .min_w(palette.text_width(220.0))
              .max_w_full()
              .child(
                Input::new(&lookup.find)
                  .appearance(false)
                  .aria_label("Search containers, images, programs, ports and hosts")
                  .h(crate::widget::scaled(40.0))
                  .min_h(px(40.0))
                  .text_size(palette.text_size(20.0)),
              ),
          )
          .when(has_words, |row| {
            row.child(
              button("lookup-clear", "Clear the search", palette)
                .on_click(cx.listener(|this, _, window, cx| {
                  this.lookup.clear(window, cx);
                  this.lookup.search(window, cx);
                }))
                .child("Clear")
                .test_support(),
            )
          }),
      )
      .child(
        div()
          .flex()
          .flex_wrap()
          .gap_x(px(20.0))
          .gap_y(px(8.0))
          .px(px(20.0))
          .child(group("lookup-shows", "What to show").children(shows))
          .child(
            group("lookup-orders", "Order")
              .child(div().text_color(palette.muted).child("Order"))
              .children(orders),
          ),
      )
      .children(lookup.only.as_ref().map(|only| {
        div()
          .flex()
          .flex_wrap()
          .gap(px(12.0))
          .items_center()
          .px(px(20.0))
          .child(
            div()
              .bg(palette.wash)
              .border_2()
              .border_color(palette.accent)
              .px(px(10.0))
              .py(px(4.0))
              .text_color(palette.strong)
              .child(format!("Only {only}")),
          )
          .child(
            button("lookup-widen", "Show all hosts", palette)
              .on_click(cx.listener(|this, _, _, cx| {
                this.lookup.only = None;
                cx.notify();
              }))
              .child("Show all hosts")
              .test_support(),
          )
      }))
      .when(!shown.count.is_empty(), |head| {
        head.child(line("lookup-count", shown.count.clone()))
      })
      .when(self.paused, |head| {
        head.child(line(
          "lookup-paused",
          "Mako is paused. Each list is from the last look at its host.".into(),
        ))
      })
      .when(!shown.less.is_empty() && shown.empty.is_none(), |head| {
        head.child(self.lookup_less(cx))
      })
      .children(shown.empty.as_ref().map(|(title, body)| {
        div()
          .id("lookup-empty")
          .aria_label(format!("{title}. {body}"))
          .flex()
          .flex_col()
          .gap(px(8.0))
          .items_start()
          .line_height(relative(1.4))
          .px(px(20.0))
          .py(px(24.0))
          .role(Role::Status)
          .child(div().text_color(palette.strong).child(title.clone()))
          .child(div().max_w_full().text_color(palette.muted).child(body.clone()))
          .when(!has_hosts, |empty| {
            empty.child(
              button("lookup-servers", "Add a host on Servers", palette)
                .border_color(palette.accent)
                .on_click(cx.listener(|this, _, window, cx| this.go(Screen::Servers, window, cx)))
                .child("Add a host on Servers")
                .test_support(),
            )
          })
          .test_support()
      }))
  }

  /// The top of the screen, one of its rows, or its foot.
  fn lookup_item(&self, index: usize, is_wide: bool, cx: &Context<Self>) -> AnyElement {
    let palette = &self.palette;
    let page = &self.lookup.page;
    let frame = |part: Div| {
      let part = part.border_color(palette.line).border_x_2();
      div()
        .px(px(24.0))
        .w_full()
        .child(div().max_w(px(1312.0)).mx_auto().w_full().child(part))
    };
    if index > page.rows().len() {
      let foot = panel(palette).border_t_0().h(px(2.0));
      return div().pb(px(24.0)).child(frame(foot)).into_any_element();
    }
    let part = || panel(palette).border_y_0();
    if index > 0 {
      return frame(part().child(self.lookup_row(&page.rows()[index - 1], is_wide, cx))).into_any_element();
    }
    div()
      .flex()
      .flex_col()
      .gap(px(24.0))
      .pt(px(24.0))
      .track_focus(page.top())
      .w_full()
      .child(
        div().px(px(24.0)).w_full().child(
          div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .max_w(px(1312.0))
            .mx_auto()
            .w_full()
            .child(heading("Lookup", 18.0, palette))
            .child(div().line_height(relative(1.4)).text_color(palette.muted).child(
              "The containers, apps and open ports of every host. A list to look things up in. It changes nothing on a \
               host.",
            )),
        ),
      )
      .child(frame(part().border_t_2().child(self.lookup_head(cx))))
      .into_any_element()
  }

  /// The box that folds the hosts that give less than a full list.
  fn lookup_less(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let less = &self.lookup.shown.less;
    let is_open = self.lookup.is_less_open;
    let title = match less.len() {
      1 => "1 host gives less than a full list.".to_owned(),
      count => format!("{count} hosts give less than a full list."),
    };
    div()
      .id("lookup-less")
      .aria_label(title.clone())
      .border_2()
      .border_color(palette.grid)
      .flex()
      .flex_col()
      .gap(px(6.0))
      .line_height(relative(1.4))
      .mx(px(20.0))
      .px(px(14.0))
      .py(px(4.0))
      .role(Role::Status)
      .child(
        div()
          .flex()
          .flex_wrap()
          .gap_x(px(14.0))
          .items_center()
          .child(div().id("lookup-less-title").max_w_full().child(title).test_support())
          .child(
            link(
              "lookup-why".into(),
              if is_open { "Hide why" } else { "Show why" },
              palette,
            )
            .aria_expanded(is_open)
            .on_click(cx.listener(move |this, _, _, cx| {
              this.lookup.is_less_open = !is_open;
              cx.notify();
            }))
            .test_support(),
          ),
      )
      .when(is_open, |notice| {
        notice.children(less.iter().map(|(name, why, lacks_docker)| {
          div()
            .id(SharedString::from(format!("less {name}")))
            .aria_label(format!("{name}: {why}"))
            .flex()
            .flex_wrap()
            .gap_x(px(10.0))
            .pb(px(6.0))
            .role(Role::ListItem)
            .child(div().text_color(palette.strong).child(name.clone()))
            .child(
              div()
                .flex_1()
                .min_w(palette.text_width(280.0))
                .max_w_full()
                .text_color(palette.muted)
                .child(why.clone())
                .when(*lacks_docker, |why| {
                  let id = SharedString::from(format!("docker {name}"));
                  let words = "What giving the agent access to Docker means";
                  why.child(
                    div().flex().child(
                      button(id, words, palette)
                        .max_w_full()
                        .h_auto()
                        .min_h(px(44.0 * self.text_scale.max(1.0)))
                        .whitespace_normal()
                        .bg(palette.panel)
                        .border_color(palette.panel)
                        .on_click(|_, _, cx| cx.open_url(DOCKER_PAGE))
                        .px(px(0.0))
                        .role(Role::Link)
                        .text_color(palette.accent_ink)
                        .child(div().min_w(px(0.0)).underline().child(words))
                        .child(crate::widget::arrows("↗", palette.accent_ink))
                        .test_support(),
                    ),
                  )
                }),
            )
            .test_support()
        }))
      })
      .test_support()
  }

  fn lookup_row(&self, row: &Row, is_wide: bool, cx: &Context<Self>) -> AnyElement {
    let palette = &self.palette;
    match row {
      Row::Foot => div()
        .line_height(relative(1.4))
        .px(px(20.0))
        .py(px(14.0))
        .text_color(palette.muted)
        .text_size(palette.text_size(18.0))
        .child("A row opens the docs of its host. Mako draws no link to a port: it cannot know which ports serve a web page.")
        .into_any_element(),
      Row::Host {
        color,
        count,
        name,
        note,
      } => div()
        .px(px(20.0))
        .child(
          div()
            .id(SharedString::from(format!("lookup host {name}")))
            .aria_label(format!("{name}, {count}. {note}"))
            .aria_level(2)
            .border_b_2()
            .border_color(palette.grid)
            .flex()
            .flex_wrap()
            .gap_x(px(14.0))
            .gap_y(px(4.0))
            .items_center()
            .line_height(relative(1.35))
            .mt(px(14.0))
            .pb(px(4.0))
            .role(Role::Heading)
            .text_color(palette.muted)
            .text_size(palette.text_size(18.0))
            .child(
              div()
                .flex()
                .gap(px(8.0))
                .items_center()
                .max_w_full()
                .text_color(palette.strong)
                .text_size(palette.text_size(22.0))
                .child(dot(MEDIUM, *color))
                .child(div().min_w(px(0.0)).child(name.clone())),
            )
            .child(div().child(count.clone()))
            .when(!note.is_empty(), |head| {
              head.child(div().flex_1().min_w(palette.text_width(260.0)).max_w_full().child(note.clone()))
            })
            .test_support(),
        )
        .into_any_element(),
      Row::More(host, count) => {
        let (label, host) = (format!("Show all {} on {host}", format::count(*count)), host.clone());
        div()
          .flex()
          .pt(px(8.0))
          .px(px(20.0))
          .child(
            button(SharedString::from(format!("lookup more {host}")), label.clone(), palette)
              .max_w_full()
              .on_click(cx.listener(move |this, _, _, cx| {
                this.lookup.open.insert(host.clone());
                cx.notify();
              }))
              .child(label)
              .test_support(),
          )
          .into_any_element()
      }
      Row::Thing(thing, names_host) => self.lookup_thing(thing, *names_host, is_wide, cx),
    }
  }

  /// What fits the search, and the words about it.
  fn lookup_rows(&self, query: &str) -> (Vec<Row>, Shown) {
    let lookup = &self.lookup;
    let wanted = query.to_lowercase();
    let mut shown = Shown::default();
    if self.hosts.is_empty() {
      let body = "Add a host, and its containers and ports show here.";
      shown.empty = Some(("No hosts yet".into(), body.into()));
      return (Vec::new(), shown);
    }
    let hosts = self
      .hosts
      .iter()
      .filter(|host| lookup.only.as_ref().is_none_or(|only| only == host.host().name()));
    let hosts: Vec<(&HostState, Option<Less>)> = hosts.map(|host| (host, less(host, self.settings.clock()))).collect();
    let is_first = |host: &HostState| is_first_look(host);
    if hosts.iter().all(|(host, _)| is_first(host)) {
      shown.empty = Some((
        "The first look is under way on every host".into(),
        "It takes a few seconds. The list fills as hosts answer.".into(),
      ));
      return (Vec::new(), shown);
    }
    let fits = |thing: &&Arc<Thing>| {
      let shows = match lookup.show {
        Show::All => true,
        Show::Ports => !thing.ports.is_empty(),
        Show::Things => thing.kind != Kind::Port,
      };
      shows && thing.fits(&wanted)
    };
    let mut groups = Vec::new();
    let mut blind = Vec::new();
    let mut found = 0;
    for (host, less) in &hosts {
      let name = host.host().name();
      let is_blind = is_first(host) || less.as_ref().is_some_and(|less| less.is_blind);
      let all = if is_blind { &[] } else { lookup.inventories.of(name) };
      found += all.len();
      if is_blind {
        blind.push(name.as_str());
      }
      if let Some(less) = less {
        shown.less.push((name.clone(), less.why.clone(), less.lacks_docker));
      }
      let things: Vec<Arc<Thing>> = all.iter().filter(fits).cloned().collect();
      groups.push((host, less, things));
    }
    let counts = groups.iter().map(|(_, _, things)| count(things));
    let (all_things, all_ports) = counts.fold((0, 0), |sum, (things, ports)| (sum.0 + things, sum.1 + ports));
    let hits: usize = groups.iter().map(|(_, _, things)| things.len()).sum();
    let hit_hosts = groups.iter().filter(|(_, _, things)| !things.is_empty()).count();
    if found == 0 && blind.is_empty() && query.is_empty() && shown.less.is_empty() {
      let looked = counted(hosts.len(), "host", "hosts");
      let body = format!("Mako looked at {looked} and found none. That is not an error.");
      shown.empty = Some(("No containers and no open ports".into(), body));
      return (Vec::new(), shown);
    }
    let on = counted(hit_hosts, "host", "hosts");
    shown.count = if query.is_empty() {
      format!(
        "{} and {} on {on}.",
        counted(all_things, "container or app", "containers and apps"),
        counted(all_ports, "open port", "open ports")
      )
    } else {
      let hits = if hits == 0 {
        let only = lookup.only.as_ref().map(|only| format!(" on {only}"));
        format!("Nothing matches \"{query}\"{}.", only.unwrap_or_default())
      } else {
        format!("{} on {on}.", counted(hits, "hit", "hits"))
      };
      if blind.is_empty() {
        hits
      } else {
        let hosts = counted(blind.len(), "host", "hosts");
        format!("{hits} {hosts} could not be searched: {}.", blind.join(", "))
      }
    };
    let mut rows = Vec::new();
    if let Some((.., all)) = &lookup.inventories.all {
      let names: HashSet<&str> = groups
        .iter()
        .filter(|(_, _, things)| !things.is_empty())
        .map(|(host, ..)| host.host().name().as_str())
        .collect();
      let things = all.iter().filter(|thing| names.contains(&*thing.host)).filter(fits);
      rows.extend(things.map(|thing| Row::Thing(thing.clone(), true)));
    } else {
      for (host, less, things) in groups {
        let name = SharedString::from(host.host().name().clone());
        let note = if is_first(host) {
          "The first look is under way.".to_owned()
        } else if let Some(less) = less {
          less.why.clone()
        } else if host.host().source() == SourceType::TrueNas {
          "TrueNAS tells Mako only the ports of its apps. Other open ports of this host do not show.".into()
        } else {
          String::new()
        };
        if things.is_empty() && (!query.is_empty() || note.is_empty()) {
          continue;
        }
        let (all, ports) = count(&things);
        rows.push(Row::Host {
          color: self.palette.gem(host.host().color()),
          count: if things.is_empty() {
            String::new()
          } else {
            format!(
              "{}, {}",
              counted(all, "container or app", "containers or apps"),
              counted(ports, "port", "ports")
            )
          },
          name: name.clone(),
          note,
        });
        let total = things.len();
        let limit = if query.is_empty() && !lookup.open.contains(&name) {
          FEW
        } else {
          total
        };
        rows.extend(things.into_iter().take(limit).map(|thing| Row::Thing(thing, false)));
        if total > limit {
          rows.push(Row::More(name, total));
        }
      }
    }
    rows.push(Row::Foot);
    (rows, shown)
  }

  fn lookup_thing(&self, thing: &Thing, names_host: bool, is_wide: bool, cx: &Context<Self>) -> AnyElement {
    let palette = &self.palette;
    let key = thing.key();
    let is_current = self.lookup.current.as_ref() == Some(&key);
    let (wash, ring) = (palette.wash, palette.strong);
    let is_faint = thing.is_stopped || thing.name.is_empty();
    let small = |text: &str| {
      div()
        .px(px(6.0))
        .text_color(palette.muted)
        .text_size(palette.text_size(17.0))
        .child(text.to_owned())
    };
    let kind = small(thing.kind_name())
      .border_1()
      .border_color(palette.line)
      .flex_none()
      .when(thing.kind == Kind::Port, Styled::border_dashed);
    let column = |share: f32| {
      let column = div().min_w(px(0.0));
      if is_wide {
        column.flex_none().w(relative(share)).pr(px(16.0))
      } else {
        column.w_full()
      }
    };
    let ports = thing.ports.iter().map(|(_, port, reach, is_local)| {
      div()
        .flex()
        .gap(px(6.0))
        .items_baseline()
        .max_w_full()
        .child(div().text_color(palette.strong).child(port.clone()))
        .child(
          div()
            .min_w(px(0.0))
            .text_color(palette.muted)
            .text_size(palette.text_size(17.0))
            .when(*is_local, |reach| {
              reach.border_b_1().border_color(palette.muted).border_dashed()
            })
            .child(reach.clone()),
        )
    });
    let host = thing.host.clone();
    div()
      .id(SharedString::from(key))
      .aria_label(thing.said())
      .border_2()
      .border_color(palette.panel)
      .cursor_pointer()
      .flex()
      .flex_wrap()
      .focus_visible(move |style| style.bg(wash).border_color(ring))
      .gap_y(px(4.0))
      .hover(move |style| style.bg(wash))
      .items_start()
      .line_height(relative(1.35))
      .min_h(px(44.0 * self.text_scale.max(1.0)))
      .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
        let host = host.to_string();
        this.go(Screen::Host(host), window, cx);
        this.show_docs(true, window, cx);
      }))
      .px(px(18.0))
      .py(px(8.0))
      .role(Role::Button)
      .when(is_current, |row| row.track_focus(&self.lookup.row_focus))
      .child(
        column(0.26)
          .flex()
          .flex_wrap()
          .gap_x(px(8.0))
          .gap_y(px(4.0))
          .items_baseline()
          .child(kind)
          .child(
            div()
              .max_w_full()
              .text_color(if is_faint { palette.muted } else { palette.strong })
              .child(if thing.name.is_empty() {
                "not known".to_owned()
              } else {
                thing.name.clone()
              }),
          )
          .when(thing.is_stopped, |name| {
            name.child(small("stopped").border_1().border_color(palette.muted).border_dashed())
          }),
      )
      .child(
        column(0.38)
          .pt(px(1.0))
          .text_color(palette.muted)
          .child(thing.what.clone()),
      )
      .child(
        column(0.36)
          .pt(px(1.0))
          .flex()
          .flex_wrap()
          .gap_x(px(12.0))
          .gap_y(px(4.0))
          .children(ports)
          .when(thing.ports.is_empty(), |ports| {
            ports.child(div().text_color(palette.muted).child("no ports"))
          })
          .when(names_host, |ports| {
            ports.child(div().text_color(palette.muted).child(format!("on {}", thing.host)))
          }),
      )
      .test_support()
      .into_any_element()
  }
}

/// How the list is sorted.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Order {
  #[default]
  Host,
  Name,
  Port,
}

/// A row of the screen.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
  Foot,
  Host {
    color: Rgba,
    count: String,
    name: SharedString,
    note: String,
  },
  More(SharedString, usize),
  /// Whether it names its host, as in a list that is not by host.
  Thing(Arc<Thing>, bool),
}

impl long_page::Row for Row {
  fn is_same(&self, other: &Self) -> bool {
    match (self, other) {
      (Self::Foot, Self::Foot) => true,
      (
        Self::Host {
          name, ..
        },
        Self::Host {
          name: other, ..
        },
      ) => name == other,
      (Self::More(host, _), Self::More(other, _)) => host == other,
      (Self::Thing(thing, _), Self::Thing(other, _)) => thing.key() == other.key(),
      _ => false,
    }
  }
}

/// What the list holds.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Show {
  #[default]
  All,
  Ports,
  Things,
}

/// The words around the list.
#[derive(Default)]
struct Shown {
  count: String,
  /// The title and the text in the place of the list.
  empty: Option<(String, String)>,
  less: Vec<(String, String, bool)>,
}

/// A container, an app or a port with no container.
#[derive(Clone, Debug, PartialEq)]
pub struct Thing {
  host: SharedString,
  is_stopped: bool,
  kind: Kind,
  /// Empty for a port whose program is not known.
  name: String,
  ports: Vec<(u16, String, String, bool)>,
  what: String,
}

impl Thing {
  fn new(kind: Kind, host: &str) -> Self {
    Self {
      host: host.to_owned().into(),
      is_stopped: false,
      kind,
      name: String::new(),
      ports: Vec::new(),
      what: String::new(),
    }
  }

  /// Whether a search finds it. Digits alone are the number of a port.
  fn fits(&self, query: &str) -> bool {
    if query.is_empty() {
      return true;
    }
    if query.bytes().all(|byte| byte.is_ascii_digit()) {
      return query
        .parse()
        .is_ok_and(|query: u16| self.ports.iter().any(|(number, ..)| *number == query));
    }
    let has = |text: &str| text.to_lowercase().contains(query);
    has(&self.name) || has(&self.what) || has(&self.host) || self.ports.iter().any(|(_, port, ..)| has(port))
  }

  fn key(&self) -> String {
    let port = self.ports.first().filter(|_| self.kind == Kind::Port);
    let name = port.map_or(&self.name, |(_, port, ..)| port);
    format!("{} {} {name}", self.host, self.kind_name())
  }

  const fn kind_name(&self) -> &'static str {
    match self.kind {
      Kind::App => "app",
      Kind::Container => "container",
      Kind::Port => "port",
    }
  }

  /// What a screen reader says.
  fn said(&self) -> String {
    let ports: Vec<&str> = self.ports.iter().map(|(_, port, ..)| port.as_str()).collect();
    let ports = ports.join(", ");
    let host = &self.host;
    let mut parts = match self.kind {
      Kind::Port if self.name.is_empty() => vec![format!("Port {ports}"), "program not known".into()],
      Kind::Port => vec![format!("Port {ports}"), format!("program {}", self.name)],
      _ => vec![format!(
        "{} {}",
        if self.kind == Kind::App { "App" } else { "Container" },
        self.name
      )],
    };
    if self.kind != Kind::Port {
      parts.extend(self.is_stopped.then(|| "stopped".to_owned()));
      parts.extend((!self.what.is_empty()).then(|| self.what.trim_end_matches('.').to_owned()));
      parts.push(if ports.is_empty() {
        "no ports".into()
      } else {
        format!("ports {ports}")
      });
    }
    format!("{}, on {host}. Opens the docs of {host}.", parts.join(", "))
  }
}

/// What runs on a host, sorted.
type Things = Arc<Vec<Arc<Thing>>>;

/// How many containers and apps these are, and how many ports they have in all.
fn count(things: &[Arc<Thing>]) -> (usize, usize) {
  let all = things.iter().filter(|thing| thing.kind != Kind::Port).count();
  (all, things.iter().map(|thing| thing.ports.len()).sum())
}

fn counted(number: usize, one: &str, more: &str) -> String {
  format!("{} {}", format::count(number), if number == 1 { one } else { more })
}

fn is_first_look(host: &HostState) -> bool {
  let agent = host.agent().as_ref();
  let looks = agent.is_none_or(|agent| agent.looks() == Some(true));
  host.look().is_none() && host.look_failure().is_none() && looks && *host.status() == Status::Connected
}

/// The place of a row in its host.
fn key_of(thing: &Thing) -> (u16, String) {
  let port = thing.ports.first().map_or(0, |(number, ..)| *number);
  (
    if thing.kind == Kind::Port { port } else { 0 },
    thing.name.to_lowercase(),
  )
}

/// Why a host gives less than a full list, if it does.
fn less(host: &HostState, clock: &Clock) -> Option<Less> {
  let agent = host.agent().as_ref();
  let is_agent = host.host().source() == SourceType::Agent;
  let blind = |why: &str| {
    Some(Less {
      is_blind: true,
      lacks_docker: false,
      why: why.into(),
    })
  };
  if is_agent && agent.and_then(Agent::looks) == Some(false) {
    return blind("Docs are turned off on this host, so nothing shows, also not from before.");
  }
  if is_agent && (is_refused(host) || agent.is_some_and(|agent| agent.looks().is_none())) {
    return blind("The agent is too old for docs. Update it on Servers.");
  }
  let failure = host.look_failure().as_deref().map(format::sentence);
  let Some(look) = host.look() else {
    return match (host.status(), failure) {
      (Status::Connected, Some(reason)) => blind(&format!("The first look failed: {reason}")),
      (Status::Connected, None) => None,
      (
        Status::CertificateChanged {
          ..
        },
        _,
      ) => blind("The certificate of this host changed. Mako will not look until you check it on Servers."),
      (
        Status::Stopped {
          reason,
          stop,
        },
        _,
      ) => blind(&format!("{} It has no list yet.", stopped(reason, *stop))),
      _ if host.last_seen().is_some() => blind("Mako has not looked at this host yet, so it has no list."),
      _ => blind("Mako has never reached this host, so it has no list."),
    };
  };
  let at = format::on_day(look.at(), mako_model::now(), clock);
  let kept = |why: String| {
    Some(Less {
      is_blind: false,
      lacks_docker: false,
      why,
    })
  };
  match host.status() {
    Status::CertificateChanged {
      ..
    } => {
      return kept(format!(
        "The certificate of this host changed. Mako will not look until you check it on Servers. Its list is from the \
         last look, {at}."
      ));
    }
    Status::Connected => {}
    Status::Offline(_) => return kept(format!("Offline. Its list is from the last look, {at}.")),
    Status::Pending => return kept(format!("Waiting for this host. Its list is from the last look, {at}.")),
    Status::Restarting(_) => {
      return kept("The agent is restarting after an update. Its list is from the last look.".into());
    }
    Status::Stopped {
      reason,
      stop,
    } => {
      return kept(format!(
        "{} Its list is from the last look, {at}.",
        stopped(reason, *stop)
      ));
    }
  }
  if let Some(reason) = failure {
    return kept(format!(
      "The last look failed: {reason} Its list is from the look before, {at}."
    ));
  }
  let inventory = look.inventory();
  let mut whys = Vec::new();
  let mut lacks_docker = false;
  for source in inventory.containers() {
    let name = program(source.name());
    match source.items() {
      Part::NoAccess(_) if is_agent => {
        lacks_docker |= name == "Docker";
        whys.push(format!(
          "The agent may not read {name}, so the containers of this host do not show. Its ports do."
        ));
      }
      Part::NoAccess(_) => whys.push(format!(
        "Mako may not read {name} on this host, so its containers do not show. Its ports do."
      )),
      Part::Failed(reason) => whys.push(format!("{name} could not be read: {}", format::sentence(reason))),
      _ => {}
    }
  }
  if let Some(reason) = inventory.apps().failure() {
    whys.push(format!("The apps could not be read: {}", format::sentence(reason)));
  }
  if let Some(reason) = inventory.ports().failure() {
    whys.push(format!("The ports could not be read: {}", format::sentence(reason)));
  }
  (!whys.is_empty()).then(|| Less {
    is_blind: false,
    lacks_docker,
    why: whys.join(" "),
  })
}

/// A button that is one choice out of a few.
fn pill(label: &'static str, is_on: bool, palette: &Palette) -> Stateful<Div> {
  button(SharedString::from(format!("lookup {label}")), label, palette)
    .max_w_full()
    .aria_toggled(if is_on { Toggled::True } else { Toggled::False })
    .text_size(palette.text_size(18.0))
    .when(is_on, |button| {
      button
        .bg(palette.wash)
        .border_color(palette.accent)
        .text_color(palette.strong)
    })
    .child(label)
}

/// The ports as a row shows them, each one once.
fn ports<'a>(ports: impl IntoIterator<Item = &'a Port>) -> Vec<(u16, String, String, bool)> {
  let mut all: Vec<(u16, String, String, bool)> = Vec::new();
  let mut ports: Vec<&Port> = ports.into_iter().collect();
  ports.sort_by_key(|port| (port.number(), port.protocol()));
  for port in ports {
    let name = port.to_string();
    let (reach, is_local) = match port.reach() {
      Reach::Addresses(addresses) => (addresses.join(", "), false),
      Reach::Any => ("any address".into(), false),
      Reach::Local => ("this host only".into(), true),
    };
    // One container can open a port on two addresses, and the wider one counts.
    if let Some(last) = all.last_mut().filter(|last| last.1 == name) {
      if last.3 || reach == "any address" {
        *last = (port.number(), name, reach, is_local);
      }
      continue;
    }
    all.push((port.number(), name, reach, is_local));
  }
  all
}

/// The name of a program that runs containers.
fn program(name: &str) -> &str {
  match name {
    "docker" => "Docker",
    "podman" => "Podman",
    "truenas" => "TrueNAS",
    name => name,
  }
}

/// The start and the end of a digest.
fn short(digest: &str) -> String {
  let (kind, code) = digest.split_once(':').unwrap_or(("sha256", digest));
  match (code.get(..4), code.len().checked_sub(4).and_then(|end| code.get(end..))) {
    (Some(start), Some(end)) if code.len() > 12 => format!("{kind}:{start}…{end}"),
    _ => format!("{kind}:{code}"),
  }
}

/// Why Mako itself stopped talking to a host, and where to mend it.
fn stopped(reason: &str, stop: Stop) -> String {
  match stop {
    Stop::KeyOwner => {
      "Stopped by Mako, which needs the name of the account that owns its key. Add it on Servers.".into()
    }
    Stop::Other if reason == Error::MissingKey.to_string() => {
      "Mako has no key for it yet. Give it one on Servers.".into()
    }
    Stop::Other => format!("Mako stopped talking to this host: {}", format::sentence(reason)),
    Stop::PlainHttp => "Stopped by Mako, because its address starts with http://. Change it on Servers.".into(),
  }
}

/// What runs on a host: the containers and apps by name, then the ports that none of them has.
fn things(host: &str, look: &Look) -> Vec<Arc<Thing>> {
  let inventory = look.inventory();
  let mut things = Vec::new();
  let mut taken = BTreeSet::new();
  let mut add = |kind: Kind, source: &str, container: &Container| {
    let mut what = container.image().clone().unwrap_or_default();
    match (container.version(), container.digest()) {
      (Some(version), _) if kind == Kind::App => what = format!("version {version}"),
      (Some(version), _) => what = format!("{what} {version}"),
      (None, Some(digest)) => what = format!("{what} {}", short(digest)),
      (None, None) => {}
    }
    if kind == Kind::Container && container.image().is_none() {
      let description = container
        .description()
        .as_deref()
        .map(format::sentence)
        .unwrap_or_default();
      what = format!("{description} {} gives no image and no version.", program(source));
    }
    if source == "podman" {
      what.push_str(" (Podman)");
    }
    taken.extend(container.ports().iter().map(|port| (port.number(), port.protocol())));
    things.push(Thing {
      is_stopped: !container.is_running(),
      name: container.name().clone(),
      ports: ports(container.ports()),
      what: what.trim().to_owned(),
      ..Thing::new(kind, host)
    });
  };
  for app in inventory.apps().read().into_iter().flatten() {
    add(Kind::App, "truenas", app);
  }
  for source in inventory.containers() {
    for container in source.items().read().into_iter().flatten() {
      add(Kind::Container, source.name(), container);
    }
  }
  let mut open: Vec<&Port> = inventory.ports().read().into_iter().flatten().collect();
  open.sort_by_key(|port| (port.number(), port.protocol()));
  for port in open {
    let program = port.program().as_deref().unwrap_or_default();
    let forwards = ["", "conmon", "docker-proxy", "pasta", "rootlessport", "slirp4netns"];
    // This is the port of a container, seen from outside it.
    if forwards.contains(&program) && taken.contains(&(port.number(), port.protocol())) {
      continue;
    }
    things.push(Thing {
      name: program.into(),
      ports: ports([port]),
      what: if program.is_empty() {
        "Program not known. Mako may not see it: it can belong to another user.".into()
      } else {
        String::new()
      },
      ..Thing::new(Kind::Port, host)
    });
  }
  things.sort_by_cached_key(|thing| (thing.kind == Kind::Port, Reverse(!thing.is_stopped), key_of(thing)));
  things.into_iter().map(Arc::new).collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  mod inventories {
    use super::*;

    mod follow {
      use mako_config::Host;
      use mako_model::{Inventory, Protocol};
      use mako_sources::Event;
      use pretty_assertions::assert_eq;

      use super::*;

      fn host(name: &str, ports: &[u16]) -> HostState {
        let mut host = HostState::new(Host::new(name, "box.lan", SourceType::Ssh).unwrap(), None, Vec::new());
        look(&mut host, ports);
        host
      }

      fn look(host: &mut HostState, ports: &[u16]) {
        let ports = ports
          .iter()
          .map(|port| Port::new(*port, Protocol::Tcp, Reach::Any))
          .collect();
        let inventory = Inventory::default().with_ports(Part::Read(ports));
        host.apply(&Event::Look(Ok(Box::new(Look::new(0, inventory)))));
      }

      /// The ports of all hosts, in the order of the list.
      fn ports(inventories: &Inventories) -> Vec<(&str, u16)> {
        let (.., all) = inventories.all.as_ref().unwrap();
        all.iter().map(|thing| (&*thing.host, thing.ports[0].0)).collect()
      }

      #[test]
      fn it_keeps_what_it_sorted_while_no_look_changes() {
        let mut hosts = vec![host("box", &[443, 22]), host("nas", &[80])];
        let mut inventories = Inventories::default();
        inventories.follow(&hosts, Order::Port);
        assert_eq!(ports(&inventories), [("box", 22), ("nas", 80), ("box", 443)]);
        let kept = |inventories: &Inventories| {
          let all = inventories.all.as_ref().map(|(.., all)| all.clone()).unwrap();
          (
            all,
            inventories.hosts["box"].1.clone(),
            inventories.hosts["nas"].1.clone(),
          )
        };
        let before = kept(&inventories);
        inventories.follow(&hosts, Order::Port);
        let after = kept(&inventories);
        assert!(Arc::ptr_eq(&before.0, &after.0) && Arc::ptr_eq(&before.1, &after.1));
        look(&mut hosts[1], &[8080]);
        inventories.follow(&hosts, Order::Port);
        let after = kept(&inventories);
        assert!(Arc::ptr_eq(&before.1, &after.1) && !Arc::ptr_eq(&before.2, &after.2));
        assert_eq!(ports(&inventories), [("box", 22), ("box", 443), ("nas", 8080)]);
      }

      #[test]
      fn it_takes_a_new_name_and_drops_a_removed_host() {
        let mut hosts = vec![host("box", &[22]), host("nas", &[80])];
        let mut inventories = Inventories::default();
        inventories.follow(&hosts, Order::Name);
        hosts[0] = host("attic", &[22]);
        inventories.follow(&hosts, Order::Name);
        assert_eq!(ports(&inventories), [("attic", 22), ("nas", 80)]);
        assert!(inventories.of("box").is_empty());
        hosts.pop();
        inventories.follow(&hosts, Order::Host);
        assert!(inventories.of("nas").is_empty() && inventories.all.is_none());
        assert_eq!(inventories.of("attic").len(), 1);
      }
    }
  }
}
