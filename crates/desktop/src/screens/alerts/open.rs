//! The panel that lists which alerts are open now.

use std::{
  cell::Cell,
  cmp::Reverse,
  collections::{HashMap, HashSet},
  rc::Rc,
};

use gpui_kit::{
  App, AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
  StatefulInteractiveElement, Styled, TestSupportExt, Window,
  component::input::{Input, InputState},
  div,
  prelude::FluentBuilder,
  px, relative,
};
use mako_config::Settings;
use mako_model::{Alert, AlertId, ItemId, Trouble, Watching};
use mako_monitor::Shown;

use super::{Page, words};
use crate::{
  app::Mako,
  format,
  screens::Screen,
  widget::{button, panel, panel_header, panel_title, text_link},
};

/// The same for the name of a host.
const LONG_NAME: usize = 40;
/// A sentence with more letters than this is cut until somebody presses it.
const LONG_TEXT: usize = 110;
/// How long a new alert carries its tag, and how long one that ended stays in the list.
const MARKED: i64 = 60_000;
/// How many alerts show at first, and how many more each press shows.
const PAGE: usize = 20;

impl Mako {
  /// Goes from a rule to the newest of its open alerts.
  pub(super) fn go_to_alerts(&mut self, rule: ItemId, window: &mut Window, cx: &mut Context<Self>) {
    let Some(shown) = self.alerts.watcher.shown() else {
      return;
    };
    let watching = shown.watching.clone();
    let open = &mut self.alerts.open;
    let list = open.list(&watching);
    let is_of = |(alert, ended): &(&Alert, Option<i64>)| alert.rule == rule && ended.is_none();
    let Some(at) = list.iter().position(is_of) else {
      return;
    };
    let id = list[at].0.id;
    // Among many alerts, those of the rule would be hard to find.
    let query = if list.len() > PAGE {
      list[at].0.rule_name.clone()
    } else {
      String::new()
    };
    open.shown = open.shown.max(at + 1);
    open.filter.update(cx, |filter, cx| filter.set_value(query, window, cx));
    self.alerts.tabs.open(Page::Open);
    if let Some(row) = open.rows.get(&id) {
      window.focus(row, cx);
    }
    open.reveal = Some((id, Rc::new(Cell::new(true))));
    cx.notify();
  }

  pub(super) fn open_alerts(
    &self,
    shown: &Shown,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> impl IntoElement + use<> {
    let (palette, open) = (&self.palette, &self.alerts.open);
    let watching = &*shown.watching;
    let list = open.list(watching);
    let query = open.filter.read(cx).value().trim().to_lowercase();
    let is_hit = |alert: &Alert| {
      let text = self.trouble(alert);
      let fields = [&alert.host_name, &alert.rule_name, &text, words::kind(&alert.trouble)];
      query.is_empty() || fields.iter().any(|field| field.to_lowercase().contains(&query))
    };
    let hits: Vec<_> = list.iter().filter(|(alert, _)| is_hit(alert)).collect();
    let page = &hits[..hits.len().min(open.shown)];

    let has_focus = |alert: &Alert| {
      let row = open.rows.get(&alert.id);
      row.is_some_and(|row| row.contains_focused(window, cx))
    };
    if let Some((at, _)) = list
      .iter()
      .enumerate()
      .find(|(_, (alert, ended))| ended.is_some() && has_focus(alert))
    {
      let started = list[at].0.started;
      let is_next = |(alert, ended): &&&(&Alert, Option<i64>)| ended.is_none() && alert.started <= started;
      let next = page
        .iter()
        .find(is_next)
        .and_then(|(alert, _)| open.rows.get(&alert.id));
      window.focus(next.unwrap_or(&open.title), cx);
    }

    let mut summary = match watching.all_alerts {
      0 => "none".to_owned(),
      1 => "1 alert".to_owned(),
      count => format!("{count} alerts"),
    };
    if watching.all_alerts > watching.alerts.len() {
      summary += &format!(", of which the newest {} are here", watching.alerts.len());
    }
    if !query.is_empty() {
      summary += &format!(", {} shown", hits.len());
    }
    if shown.is_old {
      summary = format!("As of the last contact: {summary}");
    }
    let settings = self.monitor.settings();
    let rows: Vec<_> = page
      .iter()
      .map(|(alert, ended)| self.alert_row(alert, *ended, &settings, watching, cx))
      .collect();
    let count = div()
      .id("open-alerts-count")
      .max_w_full()
      .aria_label(format!("Open now: {summary}"))
      .role(Role::Status)
      .text_color(palette.muted)
      .child(summary)
      .test_support();
    let title = panel_title(None, "Open now", palette)
      .id("open-alerts-title")
      .aria_label("Open now")
      .focus_visible(Styled::underline)
      .role(Role::Heading)
      .test_support()
      .track_focus(&open.title);
    let filter = (list.len() > PAGE || !query.is_empty()).then(|| {
      div().px(px(20.0)).pt(px(12.0)).child(
        div()
          .id("open-alerts-filter")
          .aria_label("Narrow the open alerts by host, rule or kind")
          .bg(palette.ground)
          .border_2()
          .border_color(palette.line)
          .child(
            Input::new(&open.filter)
              .appearance(false)
              .h(crate::widget::scaled(40.0))
              .min_h(px(40.0))
              .text_size(palette.text_size(20.0)),
          )
          .test_support(),
      )
    });
    let nothing = list.is_empty().then(|| {
      let count = watching.covered().count();
      let line = if count == 0 {
        "Nothing is open, and nothing can open yet: no rule covers a host.".to_owned()
      } else {
        let hosts = if count == 1 { "host" } else { "hosts" };
        format!("Nothing is wrong. The watcher watches {count} {hosts} and no rule is over its limit.")
      };
      div()
        .id("no-open-alerts")
        .aria_label(line.clone())
        .flex()
        .gap(px(12.0))
        .line_height(relative(1.4))
        .p(px(20.0))
        .child(div().bg(palette.good).flex_none().mt(px(8.0)).size(px(12.0)))
        .child(div().flex_1().min_w(px(0.0)).child(line))
        .test_support()
    });
    let no_hit = (hits.is_empty() && !list.is_empty()).then(|| {
      div()
        .p(px(20.0))
        .text_color(palette.muted)
        .child("No open alert has that in it.")
    });
    let more = (hits.len() > page.len()).then(|| {
      let label = format!("Show {} more of {}", PAGE.min(hits.len() - page.len()), hits.len());
      div().flex().px(px(20.0)).py(px(12.0)).child(
        button("more-open-alerts", label.clone(), palette)
          .max_w_full()
          .whitespace_normal()
          .h_auto()
          .min_h(px(44.0 * self.text_scale.max(1.0)))
          .on_click(cx.listener(|this, _, _, cx| {
            this.alerts.open.shown += PAGE;
            cx.notify();
          }))
          .child(label)
          .test_support(),
      )
    });
    panel(palette)
      .child(panel_header(palette).child(title).child(count))
      .children(filter)
      .children(nothing)
      .children(no_hit)
      .child(
        div()
          .id("open-alerts")
          .aria_label("Open alerts")
          .flex()
          .flex_col()
          .role(Role::List)
          .when(shown.is_old, |list| palette.old(list))
          .children(rows),
      )
      .children(more)
  }

  fn alert_row(
    &self,
    alert: &Alert,
    ended: Option<i64>,
    settings: &Settings,
    watching: &Watching,
    cx: &Context<Self>,
  ) -> impl IntoElement + use<> {
    let (palette, open) = (&self.palette, &self.alerts.open);
    let (id, clock) = (alert.id, self.settings.clock());
    let is_down = matches!(alert.trouble, Trouble::HostDown { .. });
    let color = match (ended, is_down) {
      (Some(_), _) => palette.muted,
      (None, true) => palette.bad,
      (None, false) => palette.warn,
    };
    let words = self.trouble(alert);
    let text = if is_down {
      words.clone()
    } else {
      format!("{}: {words}", alert.host_name)
    };
    let since = format::since(alert.started, mako_model::now(), clock);
    let tag = match ended {
      Some(at) => Some(format!("ended at {}", format::time(at, clock))),
      None => open.new.contains_key(&id).then(|| "new".to_owned()),
    };
    let name = |part: &str| SharedString::from(format!("{part}-{id}"));
    let spoken_tag = tag.as_ref().map(|tag| format!(", {tag}")).unwrap_or_default();
    let spoken = format!(
      "{} on {}. {words} {since}{spoken_tag}. Rule {}.",
      words::kind(&alert.trouble),
      alert.host_name,
      alert.rule_name
    );

    let is_long = words.chars().count() > LONG_TEXT || alert.host_name.chars().count() > LONG_NAME;
    let is_whole = !is_long || open.expanded.contains(&id);
    let ring = palette.accent_ink;
    let full = text.clone();
    let text = div()
      .id(name("alert-text"))
      .text_color(if ended.is_some() { palette.muted } else { palette.strong })
      .when(ended.is_some(), Styled::line_through)
      .when(!is_whole, Styled::truncate)
      .when(is_long, |text| {
        text
          .aria_expanded(is_whole)
          .aria_label(if is_whole {
            "Cut it short again"
          } else {
            "Show all of it"
          })
          .cursor_pointer()
          .focus_visible(move |style| style.text_color(ring).whitespace_normal())
          .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(full.clone()).build(window, cx))
          .on_click(cx.listener(move |this, _, _, cx| {
            let expanded = &mut this.alerts.open.expanded;
            if !expanded.remove(&id) {
              expanded.insert(id);
            }
            cx.notify();
          }))
          .role(Role::Button)
          .tab_index(0)
      })
      .child(text)
      .test_support();
    let host = match settings.hosts().iter().find(|host| host.id() == alert.host) {
      Some(host) => {
        let host = host.name().clone();
        let label = format!("Page of {host}");
        text_link(name("alert-host"), label, palette)
          .max_w_full()
          .on_click(cx.listener(move |this, _, window, cx| this.go(Screen::Host(host.clone()), window, cx)))
          .test_support()
          .into_any_element()
      }
      None => div()
        .max_w_full()
        .child("No longer a host of this Mako")
        .into_any_element(),
    };
    let has_rule = watching.setup.rules.iter().any(|rule| rule.id() == alert.rule);
    let rule = if has_rule {
      let rule = alert.rule;
      text_link(name("alert-rule"), format!("Rule: {}", alert.rule_name), palette)
        .max_w_full()
        .on_click(cx.listener(move |this, _, window, cx| this.go_to_rule(rule, window, cx)))
        .test_support()
        .into_any_element()
    } else {
      div()
        .max_w_full()
        .child(format!("Rule: {}", alert.rule_name))
        .into_any_element()
    };
    let tag_colors = if ended.is_some() {
      (palette.muted, palette.muted)
    } else {
      (palette.accent, palette.accent_ink)
    };
    let strong = palette.strong;
    let reveal = open.reveal.as_ref().filter(|(at, _)| *at == id);
    div()
      .id(name("alert"))
      .aria_label(spoken)
      .border_b_1()
      .border_color(palette.grid)
      .flex()
      .focus_visible(move |style| style.border_color(strong))
      .gap(px(12.0))
      .items_start()
      .line_height(relative(1.4))
      .min_w(px(0.0))
      .px(px(20.0))
      .py(px(10.0))
      .relative()
      .role(Role::ListItem)
      .tab_index(0)
      .children(reveal.map(|(_, hides)| self.scroll_into_view(hides)))
      .child(
        div()
          .border_2()
          .border_color(color)
          .flex()
          .flex_none()
          .items_center()
          .justify_center()
          .line_height(relative(1.0))
          .mt(px(2.0))
          .size(crate::widget::scaled(22.0))
          .text_color(color)
          .text_size(palette.text_size(18.0))
          .child(if is_down { "×" } else { "!" }),
      )
      .child(
        div()
          .flex()
          .flex_1()
          .flex_col()
          .gap(px(2.0))
          .min_w(px(0.0))
          .child(text)
          .child(
            div()
              .flex()
              .flex_wrap()
              .gap_x(px(14.0))
              .gap_y(px(2.0))
              .text_color(palette.muted)
              .text_size(palette.text_size(18.0))
              .child(div().max_w_full().child(since))
              .child(host)
              .child(rule)
              .children(tag.map(|tag| {
                div()
                  .border_1()
                  .border_color(tag_colors.0)
                  .px(px(6.0))
                  .text_color(tag_colors.1)
                  .child(tag)
              })),
          ),
      )
      .test_support()
      .when_some(open.rows.get(&id), |row, focus| row.track_focus(focus))
  }

  fn trouble(&self, alert: &Alert) -> String {
    words::trouble(&alert.host_name, &alert.trouble, self.settings.temperature())
  }
}

/// What the list of open alerts holds between two frames.
pub struct OpenAlerts {
  /// Those that ended a moment ago, and when Mako saw that.
  ended: Vec<(Alert, i64)>,
  /// The alerts of which the whole sentence shows.
  expanded: HashSet<AlertId>,
  filter: Entity<InputState>,
  /// The new alerts, and when Mako saw them first.
  new: HashMap<AlertId, i64>,
  /// The alert that the page scrolls to, until it did.
  reveal: Option<(AlertId, Rc<Cell<bool>>)>,
  rows: HashMap<AlertId, FocusHandle>,
  shown: usize,
  title: FocusHandle,
}

impl OpenAlerts {
  pub fn new(window: &mut Window, cx: &mut Context<Mako>) -> Self {
    let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Narrow by host, rule or kind"));
    cx.observe(&filter, |_, _, cx| cx.notify()).detach();
    Self {
      ended: Vec::new(),
      expanded: HashSet::new(),
      filter,
      new: HashMap::new(),
      reveal: None,
      rows: HashMap::new(),
      shown: PAGE,
      title: cx.focus_handle(),
    }
  }

  pub const fn filter(&self) -> &Entity<InputState> {
    &self.filter
  }

  /// Notes which alerts started and ended between two reports.
  pub fn follow(&mut self, old: Option<&Shown>, new: Option<&Shown>, now: i64, cx: &App) {
    let old = old.map(|shown| &*shown.watching);
    let new = new.map(|shown| &*shown.watching);
    if old.map(|old| old.id) != new.map(|new| new.id) {
      self.ended.clear();
      self.expanded.clear();
      self.new.clear();
    }
    let Some(new) = new else {
      return;
    };
    for alert in &new.alerts {
      self
        .rows
        .entry(alert.id)
        .or_insert_with(|| cx.focus_handle().tab_index(0).tab_stop(true));
    }
    self
      .ended
      .retain(|(ended, _)| new.alerts.iter().all(|alert| alert.id != ended.id));
    // Of a list that was cut nobody can say whether an alert ended or only fell off its end.
    let is_whole = |watching: &Watching| watching.all_alerts == watching.alerts.len();
    let Some(old) = old.filter(|old| old.id == new.id && is_whole(old) && is_whole(new)) else {
      return;
    };
    let ids = |watching: &Watching| -> HashSet<_> { watching.alerts.iter().map(|alert| alert.id).collect() };
    let (before, after) = (ids(old), ids(new));
    self.new.extend(after.difference(&before).map(|id| (*id, now)));
    let ended = old.alerts.iter().filter(|alert| !after.contains(&alert.id));
    self.ended.extend(ended.map(|alert| (alert.clone(), now)));
  }

  /// Lets go of the marks that are a minute old, and returns whether there were any.
  pub fn tidy(&mut self, now: i64) -> bool {
    let marks = self.ended.len() + self.new.len();
    self.ended.retain(|(_, at)| now - at < MARKED);
    self.new.retain(|_, at| now - *at < MARKED);
    marks != self.ended.len() + self.new.len()
  }

  /// The alerts to list, the newest first, each with the time it ended if it did.
  fn list<'a>(&'a self, watching: &'a Watching) -> Vec<(&'a Alert, Option<i64>)> {
    let ended = self.ended.iter().map(|(alert, at)| (alert, Some(*at)));
    let mut list: Vec<_> = watching.alerts.iter().map(|alert| (alert, None)).chain(ended).collect();
    list.sort_by_key(|(alert, _)| Reverse(alert.started));
    list
  }
}
