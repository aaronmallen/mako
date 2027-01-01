//! The change logs of all hosts and the lab.

use std::{collections::BTreeMap, path::PathBuf};

use gpui_kit::list;
use mako_monitor::{Agent, AgentUpdate, Came, Status};
use mako_sources::Stop;
use tokio::sync::watch;

use super::{super::Leave, *};
use crate::{
  screens::agent_update::is_refused,
  scroll,
  ui::{
    icon::{SMALL, dot},
    notice,
    section::{Piece, page_title, piece},
  },
};

/// How long logs gather between two that show, since each time joins and sorts all of them.
const GATHER: Duration = Duration::from_millis(100);

impl LogScreen {
  pub(super) fn arrive(&mut self, cx: &App) {
    let (Some(read), Some((target, after))) = (&self.seen, self.visit.take()) else {
      return;
    };
    let typed = |thing: &Thing| {
      thing
        .key
        .name
        .strip_prefix("typed ")
        .and_then(|n| n.parse::<usize>().ok())
    };
    let found = if let Some(n) = typed(&target) {
      read
        .things
        .iter()
        .enumerate()
        .filter(|(_, thing)| thing.key.log == target.key.log && thing.item == target.item)
        .min_by_key(|(_, thing)| typed(thing).unwrap_or_default().abs_diff(n))
        .map(|(at, _)| at)
    } else {
      read.things.iter().position(|thing| thing.key == target.key)
    };
    if let Some(at) = found {
      let key = read.things[at].key.clone();
      self.current = Some(key.clone());
      if self.at == LogPlace::Host {
        self.found = Some(key.clone());
        self.show(&key, at);
      }
      return;
    }
    let find = self.finding(cx);
    let mut choices = read.things.iter().enumerate().filter(|(_, thing)| find.lets_in(thing));
    let next = choices
      .clone()
      .find(|(_, thing)| Some(&thing.key) == after.as_ref())
      .or_else(|| choices.clone().find(|(_, thing)| thing.day <= target.day))
      .or_else(|| choices.next_back());
    self.gap = Some(if self.at == LogPlace::Changes {
      "The entry you came from is no longer there. This is the one that stood after it.".into()
    } else {
      "The entry you came for is no longer in this log. It was deleted meanwhile. The log shows the day it was on."
        .into()
    });
    if let Some((at, thing)) = next {
      let key = thing.key.clone();
      self.found = Some(key.clone());
      self.show(&key, at);
    }
  }

  /// Keep only new looks out of view. A fix to a comment or a deletion takes effect at once.
  pub(super) fn take_changes(&mut self, things: Things, fetching: &HashSet<LogOf>, cx: &App) {
    let read = Read {
      stamp: Stamp::default(),
      things,
    };
    if let Some(old) = &self.seen
      && !self.takes_next
    {
      let known: HashSet<_> = old.things.iter().map(|thing| &thing.key).collect();
      let find = self.finding(cx);
      let visible: Vec<_> = read
        .things
        .iter()
        .filter(|thing| {
          let of = thing.key.log.as_ref();
          thing.changes().is_none()
            || !self.round.has_log(of)
            || fetching.contains(of)
            || known.contains(&thing.key)
            || !find.lets_in(thing)
        })
        .cloned()
        .collect();
      let count = read.things.len() - visible.len();
      if count > 0 {
        self.seen = Some(Read {
          stamp: read.stamp,
          things: Arc::new(visible),
        });
        self.waiting = Some((read, count));
        self.reveal_saved(cx);
        return;
      }
    }
    self.news_label = None;
    self.take(Ok(Some(read)), true, cx);
  }

  fn count_line(&self, cx: &App) -> String {
    if let Some(progress) = self.round.progress() {
      return progress;
    }
    let find = self.finding(cx);
    let words = self.find.read(cx).value();
    let words = words.trim();
    if self
      .searching
      .as_ref()
      .is_some_and(|(_, at)| cx.background_executor().now().duration_since(*at) >= Duration::from_millis(300))
    {
      return format!("Searching every log for “{words}”…");
    }
    let shown = &self.shown;
    let entries = counted(shown.entries, "entry", "entries");
    let hosts = counted(shown.hosts, "host", "hosts");
    if find == Find::default() {
      let back = shown
        .since
        .map_or(String::new(), |day| format!(", back to {}", short_day(day, today())));
      if self.round.folder.is_none() {
        return format!("{entries} on {hosts}{back}. Agents look every hour.");
      }
      return format!(
        "{entries} on {hosts}{back}. Agents look every hour. Other hosts are looked at while Mako is open."
      );
    }
    let missed = self.round.missed(&find);
    if shown.entries == 0 {
      let kind = match find.kind {
        Kind::All => String::new(),
        Kind::Yours => " of yours".into(),
        kind => format!(" about {}", kind.label().to_lowercase()),
      };
      let place = match &find.of {
        None => String::new(),
        Some(LogOf::Lab) => " in the log of the whole lab".into(),
        Some(LogOf::Host(name)) => format!(" in the log of {name}"),
      };
      let gap = self.gap.as_deref().unwrap_or_default();
      let query = if words.is_empty() {
        String::new()
      } else {
        format!(" has “{words}” in it")
      };
      let extent = if missed.is_empty() {
        ", back to its start"
      } else {
        " it could read"
      };
      return format!("Nothing{kind}{query}{place}. Mako looked in every log{extent}.{missed} {gap}")
        .trim_end()
        .to_owned();
    }
    let place = match &find.of {
      None => format!("on {hosts}"),
      Some(LogOf::Lab) => "for the whole lab".into(),
      Some(LogOf::Host(name)) => format!("on {name}"),
    };
    let changes = if find.narrows() {
      format!("{} in ", counted(shown.hits, "change", "changes"))
    } else {
      String::new()
    };
    format!("{changes}{entries} {place}, from the whole of every log.{missed}")
  }

  fn search_changes(&mut self, cx: &mut Context<Mako>) {
    let Some((things, made)) = self.prepare(cx) else {
      self.searching = None;
      return;
    };
    if made.find.words.is_empty() {
      self.searching = None;
      let (rows, shown) = rows(&things, &made);
      self.page.set_rows(rows);
      self.shown = shown;
      self.made = Some(made);
      return;
    }
    if self.searching.as_ref().is_some_and(|(pending, _)| *pending == made) {
      return;
    }
    self.searching = Some((made.clone(), cx.background_executor().now()));
    let work = cx.background_executor().spawn(async move {
      let answer = rows(&things, &made);
      (made, answer)
    });
    cx.spawn(async move |this, cx| {
      cx.background_executor().timer(Duration::from_millis(300)).await;
      let _ = this.update(cx, |this, cx| {
        if this.docs.changes.searching.is_some() {
          cx.notify();
        }
      });
    })
    .detach();
    cx.spawn(async move |this, cx| {
      let (made, (rows, shown)) = work.await;
      let _ = this.update(cx, |this, cx| {
        let log = &mut this.docs.changes;
        if log.searching.as_ref().is_some_and(|(pending, _)| *pending == made) && log.finding(cx) == made.find {
          log.searching = None;
          log.page.set_rows(rows);
          log.shown = shown;
          log.made = Some(made);
          cx.notify();
        }
      });
    })
    .detach();
  }

  fn update_news(&mut self, now: Instant) {
    let (Some((read, count)), Some(seen)) = (&self.waiting, &self.seen) else {
      self.news_label = None;
      return;
    };
    if self
      .news_label
      .as_ref()
      .is_some_and(|(at, _)| now.duration_since(*at) < Duration::from_secs(60))
    {
      return;
    }
    let known: HashSet<_> = seen.things.iter().map(|thing| &thing.key).collect();
    let hosts: HashSet<_> = read
      .things
      .iter()
      .filter(|thing| !known.contains(&thing.key))
      .map(|thing| &thing.key.log)
      .collect();
    let label = if *count == 1 {
      "1 new entry. Show it".into()
    } else {
      format!(
        "{} new entries on {}. Show them",
        format::count(*count),
        counted(hosts.len(), "host", "hosts")
      )
    };
    self.news_label = Some((now, label));
  }
}

impl Mako {
  /// Shows the logs of a round as they arrive, and returns the round once all of them show. Those that come soon after
  /// one another show together.
  fn show_arrivals(
    turn: u64,
    mut receive: watch::Receiver<Round>,
    fetching: HashSet<LogOf>,
    cx: &Context<Self>,
  ) -> Task<Round> {
    cx.spawn(async move |this, cx| {
      let mut is_first = true;
      while receive.changed().await.is_ok() {
        if !is_first {
          cx.background_executor().timer(GATHER).await;
        }
        is_first = false;
        let round = receive.borrow_and_update().clone();
        let read = round.read;
        let things = cx.background_executor().spawn(async move { round.joined() }).await;
        let _ = this.update(cx, |this, cx| {
          let log = &mut this.docs.changes;
          #[cfg(test)]
          {
            log.joins += 1;
          }
          if log.turn == turn {
            // A late log can push the row under the reader past the last loaded hundred.
            let top = log.page.state().logical_scroll_top().item_ix;
            if top > 0
              && let Some(rows) = log.page.rows().get(top - 1..)
              && let Some(key) = rows.iter().rev().find_map(|row| match row {
                Row::Thing {
                  thing, ..
                } => Some(&thing.key),
                _ => None,
              })
              && let Some(index) = things.iter().position(|thing| &thing.key == key)
            {
              log.count = log.count.max((index + 1).next_multiple_of(STEP));
            }
            log.round.read = read;
            log.take_changes(things, &fetching, cx);
            cx.notify();
          }
        });
      }
      receive.borrow().clone()
    })
  }

  pub(super) fn change_origin(&self, thing: &Arc<Thing>, id: &str, cx: &Context<Self>) -> AnyElement {
    let of = &*thing.key.log;
    let palette = &self.palette;
    let label = name(of);
    let LogOf::Host(host) = of else {
      return ui::count(label, palette).self_start().into_any_element();
    };
    let color = self
      .hosts
      .iter()
      .find(|state| state.host().name() == host)
      .map_or(palette.muted, |state| palette.gem(state.host().color()));
    let short = if host.chars().count() > 22 {
      format!("{}…", host.chars().take(21).collect::<String>())
    } else {
      host.clone()
    };
    let tag = div()
      .flex()
      .items_center()
      .gap(ui::gap::WORD)
      .child(dot(SMALL, color))
      .child(
        div()
          .id("change-host")
          .when(self.settings.docs().is_some(), Styled::underline)
          .tooltip(ui::tooltip(label, palette))
          .child(short),
      );
    if self.settings.docs().is_none() {
      return tag.into_any_element();
    }
    let target = thing.clone();
    link_button(
      SharedString::from(format!("visit {id}")),
      format!("Show this entry in the log of {host}"),
      palette,
    )
    .self_start()
    .child(tag)
    .on_click(cx.listener(move |this, _, window, cx| {
      if this.may_leave(Leave::Entry(target.clone()), window, cx) {
        this.visit_entry(target.clone(), window, cx);
      }
    }))
    .test_support()
    .into_any_element()
  }

  pub(super) fn follow_changes(&mut self, cx: &mut Context<Self>) {
    let log = &mut self.docs.changes;
    log.picker.follow(self.settings.hosts());
    log.about.follow(self.settings.hosts());
    if let Some(writing) = &mut log.writing {
      writing.follow(log.about.of.as_ref());
    }
    let folder = self.settings.docs().clone();
    let order: Vec<_> = self
      .settings
      .hosts()
      .iter()
      .map(|host| LogOf::Host(host.name().clone()))
      .chain([LogOf::Lab])
      .collect();
    if log.round.folder != folder || log.round.order != order {
      log.forget();
      log.round.folder = folder;
      log.round.order = order;
    }
    let agents_only = log.round.folder.is_none();
    if agents_only && log.picker.of == Some(LogOf::Lab) {
      log.picker.of = None;
    }
    let now = cx.background_executor().now();
    if log
      .asked
      .is_some_and(|(at, busy)| busy || now.duration_since(at) < EVERY)
    {
      return;
    }
    log.asked = Some((now, true));
    log.turn += 1;
    let turn = log.turn;
    let mut fetching: HashSet<_> = self
      .docs_folder
      .now
      .hosts
      .iter()
      .filter(|(_, docs)| docs.fetched.is_some_and(|state| !state.is_done))
      .map(|(name, _)| LogOf::Host(name.clone()))
      .collect();
    let monitor = self.monitor.clone();
    if agents_only {
      monitor.ask_agents();
      for (of, (_, came)) in &log.round.agents {
        if !matches!(came, Came::All | Came::Full) {
          fetching.insert(of.clone());
        }
      }
    }
    let (send, receive) = watch::channel(log.round.clone());
    let reading = cx.background_executor().spawn(async move {
      if agents_only {
        send.send_if_modified(|round| {
          let mut changed = false;
          for of in &round.order {
            let LogOf::Host(host) = of else {
              continue;
            };
            let mark = round.agents.get(of).map(|(mark, _)| *mark);
            if let Some(agent) = monitor.agent_log(host, mark) {
              round.agents.insert(of.clone(), (agent.mark, agent.came));
              if let Some(page) = agent.page {
                round.logs.insert(
                  of.clone(),
                  Read {
                    stamp: Stamp::default(),
                    things: things(&Arc::new(of.clone()), page),
                  },
                );
                changed = true;
              }
            } else {
              round.agents.remove(of);
              changed |= round.logs.remove(of).is_some();
            }
          }
          round.read = round.order.len();
          changed
        });
        return Ok(());
      }
      let stamps = send
        .borrow()
        .logs
        .iter()
        .map(|(of, read)| (of.clone(), read.stamp))
        .collect();
      monitor.logs(&stamps, |of, read| {
        let read = match read {
          Ok(None) => return,
          Ok(Some((stamp, page))) => Ok(Read {
            stamp,
            things: things(&Arc::new(of.clone()), page),
          }),
          Err(problem) => Err(problem),
        };
        send.send_if_modified(|round| round.take(of, read));
      })
    });
    let showing = Self::show_arrivals(turn, receive, fetching, cx);
    cx.spawn(async move |this, cx| {
      let round = showing.await;
      let result = reading.await;
      let _ = this.update(cx, |this, cx| {
        let log = &mut this.docs.changes;
        if log.turn == turn {
          log.round.read = round.order.len();
          log.round.agents = round.agents;
          log.round.logs = round.logs;
          log.round.problems = round.problems;
          log.problem = None;
          log.update_news(cx.background_executor().now());
          log.asked = Some((cx.background_executor().now(), false));
          if this.screen == Screen::Changes {
            log.arrive(cx);
          }
          if let Err(problem) = result {
            log.round.logs.clear();
            log.round.problems.clear();
            log.take(Err(problem), false, cx);
          }
          cx.notify();
        }
      });
    })
    .detach();
  }

  pub(crate) fn open_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let log = &mut self.docs.changes;
    log.picker.open = false;
    if self.docs.from_changes.is_some() {
      log.asked = None;
      return;
    }
    log.visit = None;
    log.page.reset();
    log.count = STEP;
    log.current = None;
    log.found = None;
    log.go_to.update(cx, |field, cx| field.set_value("", window, cx));
    log.opened.clear();
    log.stop_search(window, cx);
    if !log.asked.is_some_and(|(_, busy)| busy) {
      log.asked = None;
    }
  }

  pub(crate) fn press_changes(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
    matches!(key, "j" | "k" | "up" | "down" | "g" | "/" | "f" | "w" | "c")
      && self.press_in_log(LogPlace::Changes, key, window, cx)
  }

  pub(crate) fn render_changes(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
    let log = &mut self.docs.changes;
    log.page.size_for(window, &self.fonts, self.palette.face.custom);
    log.search_changes(cx);
    if log.news_label.is_none() && log.waiting.is_some() && !log.asked.is_some_and(|(_, busy)| busy) {
      log.update_news(cx.background_executor().now());
    }
    let state = log.page.state().clone();
    let draw = cx.processor(|this, index: usize, _, cx| this.changes_item(index, cx));
    let first = state.logical_scroll_top().item_ix.saturating_sub(1);
    let sticky = log.page.rows().get(..=first).and_then(|rows| {
      rows.iter().rev().find_map(|row| match row {
        Row::Day(day) => Some(day.clone()),
        _ => None,
      })
    });
    div()
      .id("changes")
      .relative()
      .size_full()
      .aria_label("Changes of all hosts and the whole lab, newest first")
      .role(Role::Feed)
      .child(list(state.clone(), draw).size_full())
      .when_some(
        sticky.filter(|_| !matches!(log.page.rows().get(first), Some(Row::Day(_)))),
        |page, day| {
          page.child(
            div().absolute().top_0().w_full().px(ui::gap::SECTION).child(
              div()
                .max_w(px(1312.0))
                .mx_auto()
                .bg(self.palette.panel)
                .child(row::heading(&self.palette).mt_0().pt(ui::gap::TIGHT).child(day)),
            ),
          )
        },
      )
      .child(scroll::page(&state))
      .children(self.log_news(LogPlace::Changes, cx))
      .test_support()
      .into_any_element()
  }

  pub(crate) fn scroll_changes(&self, distance: Pixels) {
    self.docs.changes.page.state().scroll_by(distance);
  }

  pub(in crate::screens::docs) fn show_saved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let log = &mut self.docs.changes;
    let Some(key) = log.hidden.take() else {
      return;
    };
    log.kind = Kind::All;
    log.stop_search(window, cx);
    self.pick_host(false, None, window, cx);
    let log = &mut self.docs.changes;
    log.follow(cx);
    log.reveal = Some(key);
    log.reveal_saved(cx);
  }

  pub(in crate::screens::docs) fn visit_entry(
    &mut self,
    target: Arc<Thing>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let LogOf::Host(name) = &*target.key.log else {
      return;
    };
    let Some(id) = self
      .settings
      .hosts()
      .iter()
      .find(|host| host.name() == name)
      .map(mako_config::Host::id)
    else {
      return;
    };
    self.show_screen(Screen::Host(name.clone()), window, cx);
    self.docs.from_changes = Some(id);
    self.docs.changes.current = Some(target.key.clone());
    let mut rows = self
      .docs
      .changes
      .page
      .rows()
      .iter()
      .skip_while(|row| !is_key(row, &target.key))
      .skip(1);
    let after = rows.find_map(|row| match row {
      Row::Thing {
        thing, ..
      } => Some(thing.key.clone()),
      _ => None,
    });
    self.docs.changes.visit = Some((target.clone(), after));
    self.docs.is_open = true;
    self.docs.tabs.open(DocsTab::Log);
    self.docs.log.forget();
    self.docs.log.visit = Some((target, None));
    self.docs.log.take_focus(window, cx);
    self.remember_docs();
    self.show_hosts();
    self.follow_log(cx);
  }

  fn changes_empty(&self, cx: &App) -> Option<impl IntoElement + use<>> {
    let log = &self.docs.changes;
    if log.round.progress().is_some() || log.problem.is_some() || log.finding(cx) != Find::default() {
      return None;
    }
    // The box that counts them says why there is nothing.
    if self.hosts.iter().any(keeps_docs_back) {
      return None;
    }
    let (title, body) = if self.settings.hosts().is_empty() {
      (
        "No hosts yet",
        "Add the computers of your lab, and what changes on them shows here.",
      )
    } else if self.settings.docs().is_none() && log.shown.entries == 0 {
      let has_agent = self
        .settings
        .hosts()
        .iter()
        .any(|host| host.source() == SourceType::Agent);
      let title = if has_agent {
        "No agent has sent a log yet"
      } else {
        "No log to show"
      };
      (title, "Only hosts with an agent keep a log without a docs folder.")
    } else if log.shown.entries == 0 {
      (
        "No changes yet",
        "Mako writes here what is different from the look before, for every host.",
      )
    } else {
      return None;
    };
    Some(empty("changes-empty", title, body, &self.palette).test_support())
  }

  fn changes_filters(&self, cx: &Context<Self>) -> Div {
    let log = &self.docs.changes;
    let palette = &self.palette;
    let count = log.count_line(cx);
    let narrowed = log.finding(cx) != Find::default();
    div()
      .flex()
      .flex_col()
      .child(
        panel_header(palette)
          .child(
            text_input(&log.find, "Search every change log", false, palette)
              .flex_1()
              .min_w(palette.text_width(220.0))
              .max_w_full(),
          )
          .child(self.host_picker(false, cx))
          .child(go_to(log, palette)),
      )
      .child(self.log_kinds(
        LogPlace::Changes,
        &[
          Kind::All,
          Kind::Software,
          Kind::Containers,
          Kind::Apps,
          Kind::Ports,
          Kind::Facts,
          Kind::Yours,
        ],
        cx,
      ))
      .child(
        div()
          .flex()
          .flex_wrap()
          .items_center()
          .gap(ui::gap::ROW)
          .px(ui::gap::EDGE)
          .pt(ui::gap::WORD)
          .child(
            div()
              .id("changes-count")
              .when(log.round.read == 0 || log.round.progress().is_none(), |line| {
                line.role(Role::Status)
              })
              .aria_label(count.clone())
              .line_height(relative(1.4))
              .text_color(palette.muted)
              .min_w(palette.text_width(200.0))
              .max_w_full()
              .flex_1()
              .child(count)
              .test_support(),
          )
          .child(if narrowed {
            button("changes-reset", "Show everything", palette)
              .on_click(cx.listener(|this, _, window, cx| {
                let log = &mut this.docs.changes;
                log.kind = Kind::All;
                log.stop_search(window, cx);
                this.pick_host(false, None, window, cx);
              }))
              .child("Show everything")
              .test_support()
              .into_any_element()
          } else {
            ui::room("Show everything").into_any_element()
          }),
      )
  }

  fn changes_item(&self, index: usize, cx: &Context<Self>) -> AnyElement {
    let log = &self.docs.changes;
    let palette = &self.palette;
    let frame = div().w_full().px(ui::gap::SECTION);
    let part = div().w_full().max_w(px(1312.0)).mx_auto();
    let body = if index == 0 {
      part
        .flex()
        .flex_col()
        .gap(ui::gap::ROW)
        .pt(ui::gap::SECTION)
        .track_focus(log.page.top())
        .child(page_title("Changes", palette))
        .child(
          div()
            .text_color(palette.muted)
            .child("What changed on every host and in the whole lab, newest first."),
        )
        .when(self.settings.docs().is_none(), |head| {
          head.child(self.docs_first_use(cx))
        })
        .children(self.changes_warnings())
        .child(
          piece(Piece::Top, palette)
            .mt(ui::gap::ROW)
            .pb(ui::gap::ROW)
            .child(self.changes_filters(cx))
            .children(self.changes_kept_back(cx))
            .children(self.changes_less(cx))
            .children(self.changes_progress())
            .child(self.log_writer(
              LogPlace::Changes,
              self.settings.docs().is_some() && !self.docs_folder.has_folder_problem() && log.problem.is_none(),
              cx,
            ))
            .children(self.changes_empty(cx)),
        )
    } else if index > log.page.rows().len() {
      part.pb(ui::gap::SECTION).child(
        piece(Piece::Foot, palette)
          .px(ui::gap::EDGE)
          .py(ui::gap::ROW)
          .text_color(palette.muted)
          .when_some(
            log
              .shown
              .since
              .filter(|_| log.page.rows().last().is_some_and(|row| !matches!(row, Row::Older(_)))),
            |foot, since| {
              foot.child(format!(
                "Showing back to {}, where the oldest log starts.",
                short_day(since, today())
              ))
            },
          ),
      )
    } else {
      part.child(piece(Piece::Middle, palette).child(self.log_row(LogPlace::Changes, index - 1, cx)))
    };
    frame.child(body).into_any_element()
  }

  fn changes_kept_back(&self, cx: &Context<Self>) -> Option<Div> {
    let hosts = self.hosts.iter().filter(|host| keeps_docs_back(host));
    let names: Vec<_> = hosts.map(|host| host.host().name().as_str()).collect();
    let words = self.kept_back_box("changes-kept-back", &names, ("change log", "change logs"), cx)?;
    Some(div().mt(ui::gap::ROW).mx(ui::gap::EDGE).child(words))
  }

  fn changes_less(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
    let log = &self.docs.changes;
    let docs = &self.docs_folder.now;
    if log.problem.is_some() || docs.problem.is_some() {
      return None;
    }
    let hosts = self.settings.hosts();
    if log.round.read != hosts.len() + 1 {
      return None;
    }
    let less: Vec<_> = hosts
      .iter()
      .filter_map(|host| {
        let name = host.name();
        let problem = log.round.problems.get(&LogOf::Host(name.clone()));
        let why = match problem {
          None if log.round.folder.is_none() && host.source() != SourceType::Agent => {
            "No agent, so it has a log only once there is a docs folder.".into()
          }
          Some(Problem::Broken(_)) => "Its log.md is not text that Mako can read. Mako leaves the file alone.".into(),
          Some(Problem::Newer) => "A newer Mako wrote its log. Update Mako to read it.".into(),
          Some(Problem::Unanswered) => format!("Docs named {name} are in the folder already."),
          Some(problem) => format::sentence(&format!("Mako cannot read its log: {}", reason(problem))),
          None
            if docs
              .hosts
              .get(name)
              .is_some_and(|host| host.problem == Some(Problem::ReadOnly)) =>
          {
            "Its log may not be written. New changes wait in Mako.".into()
          }
          None => {
            let state = self.hosts.iter().find(|host| host.host().name() == name);
            if log.round.folder.is_none()
              && !log.round.agents.contains_key(&LogOf::Host(name.clone()))
              && state
                .is_none_or(|host| matches!(host.status(), Status::Offline(_) | Status::Pending) && !is_refused(host))
            {
              return Some((name, "Offline. No log yet.".into(), false));
            }
            let host = state?;
            // A box of its own counts these.
            if keeps_docs_back(host) {
              return None;
            }
            let has_log = log
              .round
              .logs
              .get(&LogOf::Host(name.clone()))
              .is_some_and(|read| !read.things.is_empty());
            if log.round.folder.is_none()
              && let Some(why) = log.round.agent_reason(host, self.settings.clock())
            {
              return Some((name, why, false));
            }
            let failed = docs.hosts.get(name).is_some_and(|docs| docs.agent_failure.is_some());
            incomplete(host, self.settings.clock(), has_log, failed)?
          }
        };
        Some((name, why, problem == Some(&Problem::Unanswered)))
      })
      .collect();
    if less.is_empty() {
      return None;
    }
    let palette = &self.palette;
    let open = log.round.is_open;
    let verb = if less.len() == 1 { "gives" } else { "give" };
    let action = if open { "Hide why" } else { "Show why" };
    let title = format!(
      "{} of {} {verb} less than a full log.",
      less.len(),
      counted(hosts.len(), "host", "hosts")
    );
    let toggle = link_button("changes-less", format!("{title} {action}"), palette)
      .aria_expanded(open)
      .on_click(cx.listener(move |this, _, _, cx| {
        this.docs.changes.round.is_open = !open;
        cx.notify();
      }))
      .child(div().underline().child(action))
      .test_support();
    Some(
      notice::folded(div().max_w_full().child(title), toggle, palette)
        .mt(ui::gap::ROW)
        .mx(ui::gap::EDGE)
        .when(open, |panel| {
          panel.children(less.into_iter().map(|(name, why, question)| {
            let line = format!("{name}: {why}");
            let reason = div()
              .flex()
              .flex_col()
              .gap(ui::gap::WORD)
              .items_start()
              .child(why)
              .when(question, |reason| {
                reason.child(
                  button(
                    SharedString::from(format!("changes-servers-{name}")),
                    "Say on Servers whose they are",
                    palette,
                  )
                  .on_click(cx.listener(|this, _, window, cx| this.go(Screen::Servers, window, cx)))
                  .child("Say on Servers whose they are")
                  .test_support(),
                )
              });
            notice::reason(name.clone(), reason, palette)
              .id(SharedString::from(format!("changes-why-{name}")))
              .aria_label(line)
              .test_support()
          }))
        }),
    )
  }

  fn changes_progress(&self) -> Option<impl IntoElement + use<>> {
    let sending: Vec<_> = self
      .settings
      .hosts()
      .iter()
      .filter_map(|host| {
        let name = host.name();
        let fetched = self.docs_folder.now.hosts.get(name)?.fetched?;
        (!fetched.is_done).then_some((name.as_str(), fetched))
      })
      .collect();
    let ((last, fetched), rest) = sending.split_last()?;
    let text = if rest.is_empty() {
      progress(last, fetched)
    } else {
      let names = rest.iter().map(|(name, _)| *name).collect::<Vec<_>>().join(", ");
      let entries = counted(
        sending.iter().map(|(_, fetched)| fetched.entries).sum(),
        "entry",
        "entries",
      );
      format!(
        "Getting the logs from the agents of {names} and {last}: {entries} so far. You can read while it runs. Older entries join at the bottom."
      )
    };
    Some(placed(waiting("changes-progress", text, &self.palette)).test_support())
  }

  fn changes_warnings(&self) -> Option<impl IntoElement + use<>> {
    let log = &self.docs.changes;
    let docs = &self.docs_folder.now;
    let palette = &self.palette;
    let (title, body) = if let Some(problem) = log.problem.as_ref().or(docs.problem.as_ref()) {
      match problem {
        Problem::Gone => ("Mako cannot find the docs folder", "A drive may be unplugged or a share not mounted. Mako makes no new folder in its place. The logs come back when the folder does.".into()),
        Problem::Full => ("The disk with the docs folder is full", "Mako cannot save. What it has to write waits until there is room.".into()),
        Problem::ReadOnly => ("Mako may read the docs folder but not write to it", "The logs show. What Mako has to write waits until it may.".into()),
        _ => ("Mako cannot read the docs folder", format::sentence(&reason(problem))),
      }
    } else if let Some(problem) = log.round.problems.get(&LogOf::Lab) {
      let why = match problem {
        Problem::Broken(_) => "lab-log.md is not text that Mako can read. Mako leaves the file alone.".into(),
        Problem::Newer => "A newer Mako wrote lab-log.md. Update Mako to read it.".into(),
        _ => format::sentence(&format!("Mako cannot read lab-log.md: {}", reason(problem))),
      };
      (
        "Mako cannot read the log of the whole lab",
        format!("{why} The logs of the hosts show below."),
      )
    } else if docs.lab.problem == Some(Problem::ReadOnly) {
      (
        "Mako cannot write the log of the whole lab",
        "lab-log.md may not be written. Its entries show below. You can still write entries for hosts.".into(),
      )
    } else {
      return None;
    };
    Some(notice::notice("changes-warning", Tone::Warning, title, [body], palette).test_support())
  }

  /// Starts a round that reads nothing, and returns what brings it a log with this many changes of a host. Dropping that ends the round.
  #[cfg(test)]
  pub(crate) fn hold_changes(&mut self, cx: &Context<Self>) -> impl Fn(&str, usize) + use<> {
    let log = &mut self.docs.changes;
    log.turn += 1;
    log.asked = Some((cx.background_executor().now(), true));
    log.round.logs.clear();
    let (send, receive) = watch::channel(log.round.clone());
    Self::show_arrivals(log.turn, receive, HashSet::new(), cx).detach();
    move |host, changes| {
      let of = LogOf::Host(host.into());
      let entry = Entry::new(EntryKind::Changes, 0, 3_600_000)
        .with_id("a1-1".into())
        .with_lines(vec![Line::new(Sign::Came, "Installed curl"); changes]);
      let read = Read {
        stamp: Stamp::default(),
        things: things(&Arc::new(of.clone()), Page::of(&[entry])),
      };
      send.send_if_modified(|round| round.take(of, Ok(read)));
    }
  }
}

#[derive(Clone, Default)]
pub(super) struct Round {
  agents: BTreeMap<LogOf, (u64, Came)>,
  folder: Option<PathBuf>,
  is_open: bool,
  logs: BTreeMap<LogOf, Read>,
  order: Vec<LogOf>,
  pub(super) problems: BTreeMap<LogOf, Problem>,
  read: usize,
}

impl Round {
  fn agent_reason(&self, host: &HostState, clock: &Clock) -> Option<String> {
    let of = LogOf::Host(host.host().name().clone());
    let latest = self.logs.get(&of).and_then(|read| {
      read.things.iter().find_map(|thing| match &thing.item.kind {
        ItemKind::Found {
          entry, ..
        } => Some(entry),
        _ => None,
      })
    });
    match self.agents.get(&of).map(|(_, came)| came) {
      Some(Came::Failed(reason)) => Some(format!(
        "Its agent could not send the log: {} Mako asks again.",
        format::sentence(reason)
      )),
      Some(Came::Full) => Some(match latest {
        Some(entry) => format!(
          "This log is here only up to {}, since the rest takes too much memory. A docs folder keeps all of it.",
          format::on_day(entry.to(), mako_model::now(), clock)
        ),
        None => "This log takes too much memory. A docs folder keeps all of it.".into(),
      }),
      Some(Came::Short) => Some(match latest {
        Some(entry) => format!(
          "Its agent sent its log only up to {}. Mako asks again.",
          format::on_day(entry.to(), mako_model::now(), clock)
        ),
        None => "Its agent has sent nothing yet. Mako asks again.".into(),
      }),
      Some(Came::Part) if latest.is_some() && host.is_online() => Some("Its agent is sending its log.".into()),
      _ if host.is_online() && host.agent().as_ref().and_then(Agent::looks) == Some(true) && latest.is_none() => {
        Some("Connected. Its agent has sent nothing yet.".into())
      }
      _ => None,
    }
  }

  /// Whether Mako read a log of this host or the lab. With a folder, a host with no docs yet has none.
  fn has_log(&self, of: &LogOf) -> bool {
    let read = self.logs.get(of);
    read.is_some_and(|read| self.folder.is_none() || !read.is_before_docs())
  }

  fn joined(&self) -> Things {
    joined(
      self
        .order
        .iter()
        .filter_map(|of| self.logs.get(of).map(|read| &read.things)),
    )
  }

  fn missed(&self, find: &Find) -> String {
    if find.words.is_empty() {
      return String::new();
    }
    let names: Vec<_> = self
      .problems
      .keys()
      .filter(|of| find.of.as_ref().is_none_or(|chosen| chosen == *of))
      .map(|of| match of {
        LogOf::Lab => "the whole lab",
        LogOf::Host(host) => host.as_str(),
      })
      .collect();
    match names.split_last() {
      None => String::new(),
      Some((name, [])) => format!(" {name} could not be searched."),
      Some((last, rest)) if names.len() <= 4 => format!(
        " {} hosts could not be searched: {} and {last}.",
        names.len(),
        rest.join(", ")
      ),
      _ => format!(
        " {} hosts could not be searched. The box below names them.",
        names.len()
      ),
    }
  }

  fn progress(&self) -> Option<String> {
    self.folder.as_ref()?;
    let total = self.order.len().checked_sub(1)?;
    if self.read >= self.order.len() {
      None
    } else if total == 0 {
      Some("Reading the log of the whole lab…".into())
    } else if self.read == 0 {
      Some(format!("Reading the logs of {}…", counted(total, "host", "hosts")))
    } else {
      Some(format!(
        "Read {} of {total} logs so far. The others join as they are read.",
        self.read
      ))
    }
  }

  /// Takes what the file of a log gave. It says whether the list changed.
  fn take(&mut self, of: LogOf, read: Result<Read, Problem>) -> bool {
    let is_changed = match read {
      Ok(read) => {
        self.problems.remove(&of);
        self.logs.insert(of, read);
        true
      }
      Err(problem) => {
        self.problems.insert(of.clone(), problem);
        self.logs.remove(&of).is_some()
      }
    };
    self.read = self.logs.len() + self.problems.len();
    is_changed
  }

  #[cfg(test)]
  pub(super) fn has_host_without_docs(&self) -> bool {
    self.folder.is_some()
      && self
        .logs
        .iter()
        .any(|(of, read)| *of != LogOf::Lab && read.is_before_docs())
  }
}

pub(super) fn name(of: &LogOf) -> SharedString {
  match of {
    LogOf::Host(host) => host.clone().into(),
    LogOf::Lab => "The whole lab".into(),
  }
}

fn incomplete(host: &HostState, clock: &Clock, has_log: bool, failed: bool) -> Option<String> {
  let agent = host.agent().as_ref();
  let is_agent = host.host().source() == SourceType::Agent;
  let why = match host.status() {
    Status::CertificateChanged {
      ..
    } => "Its certificate changed.".into(),
    Status::Stopped {
      stop,
      reason,
    } => match stop {
      Stop::KeyOwner => "Stopped by Mako, which needs the owner of its key.".into(),
      Stop::PlainHttp => "Stopped by Mako, because its address starts with http://.".into(),
      Stop::Other => format!("Stopped by Mako: {}", format::sentence(reason)),
    },
    Status::Restarting(_) => "Its agent is restarting.".into(),
    Status::Offline(_) if agent.is_some_and(|agent| *agent.update() == AgentUpdate::NotBack) => {
      "Its agent is not back after its update.".into()
    }
    _ if is_agent && agent.and_then(Agent::looks) == Some(false) => "Docs are turned off on this host.".into(),
    _ if is_agent && (is_refused(host) || agent.is_some_and(|agent| agent.looks().is_none())) => {
      return Some("Its agent is too old for a log. Update it on Servers.".into());
    }
    Status::Offline(_) => match host.last_seen() {
      Some(at) => format!("Offline since {}.", format::on_day(at, mako_model::now(), clock)),
      None => "Mako has never reached this host.".into(),
    },
    Status::Pending => "Waiting for this host.".into(),
    Status::Connected if failed => "Its agent could not send its log. Mako asks again.".into(),
    Status::Connected if host.look_failure().is_some() => "The last look failed.".into(),
    Status::Connected => {
      if let Some(look) = host.look() {
        let inventory = look.inventory();
        let facts = inventory.facts();
        let partial = [
          facts.addresses().failure(),
          facts.computer().failure(),
          facts.cpu().failure(),
          facts.disks().failure(),
          facts.gpus().failure(),
          facts.kernel().failure(),
          facts.memory().failure(),
          facts.system().failure(),
          inventory.apps().failure(),
          inventory.ports().failure(),
        ]
        .iter()
        .any(Option::is_some)
          || inventory
            .containers()
            .iter()
            .any(|source| source.items().failure().is_some())
          || inventory
            .software()
            .iter()
            .any(|source| source.items().failure().is_some());
        return partial.then(|| "The last look could not read everything. Its log may lack some changes.".into());
      }
      "The first look is under way.".into()
    }
  };
  let effect = if has_log {
    "Its log may lack the newest changes."
  } else {
    "No log yet."
  };
  Some(format!("{why} {effect}"))
}

#[cfg(test)]
mod tests {
  use super::*;

  mod round {
    use super::*;

    mod agent_reason {
      use mako_config::Host;
      use mako_sources::Event;
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_distinguishes_a_partial_log_from_one_that_stopped_short() {
        let mut host = HostState::new(Host::new("box", "box.lan", SourceType::Agent).unwrap(), None, vec![]);
        host.apply(&Event::Connected("agent".into()));
        let of = LogOf::Host("box".into());
        let entry = Entry::new(EntryKind::Changes, 0, 3_600_000)
          .with_id("a1-1".into())
          .with_lines(vec![Line::new(Sign::Came, "Installed curl")]);
        let mut round = Round::default();
        round.logs.insert(
          of.clone(),
          Read {
            stamp: Stamp::default(),
            things: things(&Arc::new(of.clone()), Page::of(&[entry])),
          },
        );
        for (came, words) in [
          (Came::Part, "sending its log"),
          (Came::Full, "too much memory"),
          (Came::Short, "Mako asks again"),
          (Came::Failed("busy".into()), "busy"),
        ] {
          round.agents.insert(of.clone(), (1, came));
          assert!(round.agent_reason(&host, &Clock::TwentyFour).unwrap().contains(words));
        }
        round.agents.insert(of, (2, Came::All));
        assert_eq!(round.agent_reason(&host, &Clock::TwentyFour), None);
      }
    }
  }
}
