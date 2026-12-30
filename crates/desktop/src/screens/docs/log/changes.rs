//! The change logs of all hosts and the lab.

use std::{collections::BTreeMap, path::PathBuf};

use gpui_kit::{Pixels, component::tooltip::Tooltip, list};
use tokio::sync::mpsc;

use super::*;
use crate::{icon::gem, scroll, widget::panel};

impl LogScreen {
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
            || !self.round.logs.contains_key(of)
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
        return;
      }
    }
    self.news_label = None;
    self.take(Ok(Some(read)), true, cx);
  }

  fn count_line(&self, cx: &App) -> String {
    let find = self.finding(cx);
    let shown = &self.shown;
    let entries = counted(shown.entries, "entry", "entries");
    let hosts = counted(shown.hosts, "host", "hosts");
    if find == Find::default() {
      let back = shown
        .since
        .map_or(String::new(), |day| format!(", back to {}", short_day(day, today())));
      return format!(
        "{entries} on {hosts}{back}. Agents look every hour. Other hosts are looked at while Mako is open."
      );
    }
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
      return format!("Nothing{kind}{place}. Mako looked in every log, back to its start. {gap}")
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
    format!("{changes}{entries} {place}, from the whole of every log.")
  }

  fn update_news(&mut self) {
    let (Some((read, count)), Some(seen)) = (&self.waiting, &self.seen) else {
      self.news_label = None;
      return;
    };
    if self
      .news_label
      .as_ref()
      .is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(60))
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
    self.news_label = Some((Instant::now(), label));
  }
}

impl Mako {
  pub(super) fn change_origin(&self, of: &LogOf) -> AnyElement {
    let palette = &self.palette;
    let label = name(of);
    let LogOf::Host(host) = of else {
      return div()
        .self_start()
        .bg(palette.wash)
        .px(px(8.0))
        .child(label)
        .into_any_element();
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
    div()
      .flex()
      .items_center()
      .gap(px(8.0))
      .child(gem(14.0, color))
      .child(
        div()
          .id("change-host")
          .text_color(palette.accent_ink)
          .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
          .child(short),
      )
      .into_any_element()
  }

  pub(super) fn follow_changes(&mut self, cx: &mut Context<Self>) {
    let log = &mut self.docs.changes;
    log.picker.follow(self.settings.hosts());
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
    if log.round.folder.is_none() || log.asked.is_some_and(|(at, busy)| busy || at.elapsed() < EVERY) {
      return;
    }
    log.asked = Some((Instant::now(), true));
    log.turn += 1;
    let turn = log.turn;
    let fetching: HashSet<_> = self
      .docs_folder
      .now
      .hosts
      .iter()
      .filter(|(_, docs)| docs.fetched.is_some_and(|state| !state.is_done))
      .map(|(name, _)| LogOf::Host(name.clone()))
      .collect();
    let monitor = self.monitor.clone();
    let mut round = log.round.clone();
    let (send, mut receive) = mpsc::unbounded_channel();
    let reading = cx.background_executor().spawn(async move {
      let stamps = round.logs.iter().map(|(of, read)| (of.clone(), read.stamp)).collect();
      let result = monitor.logs(&stamps, |of, read| {
        match read {
          Ok(None) => return,
          Ok(Some((stamp, page))) => {
            let things = things(&Arc::new(of.clone()), page);
            round.logs.insert(
              of,
              Read {
                stamp,
                things,
              },
            );
          }
          Err(_) => {
            if round.logs.remove(&of).is_none() {
              return;
            }
          }
        }
        let all = joined(
          round
            .order
            .iter()
            .filter_map(|of| round.logs.get(of).map(|read| &read.things)),
        );
        let _ = send.send(all);
      });
      (round, result)
    });
    cx.spawn(async move |this, cx| {
      while let Some(things) = receive.recv().await {
        let _ = this.update(cx, |this, cx| {
          let log = &mut this.docs.changes;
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
            log.take_changes(things, &fetching, cx);
            cx.notify();
          }
        });
      }
      let (round, result) = reading.await;
      let _ = this.update(cx, |this, cx| {
        let log = &mut this.docs.changes;
        if log.turn == turn {
          log.round = round;
          log.update_news();
          log.asked = Some((Instant::now(), false));
          if let Err(problem) = result {
            log.round.logs.clear();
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
    matches!(key, "j" | "k" | "up" | "down" | "g") && self.press_in_log(LogPlace::Changes, key, window, cx)
  }

  pub(crate) fn render_changes(&mut self, cx: &mut Context<Self>) -> AnyElement {
    let log = &mut self.docs.changes;
    log.follow(cx);
    if log.news_label.is_none() && log.waiting.is_some() && !log.asked.is_some_and(|(_, busy)| busy) {
      log.update_news();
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
            div().absolute().top_0().w_full().px(px(24.0)).child(
              div()
                .max_w(px(1312.0))
                .mx_auto()
                .bg(self.palette.panel)
                .px(px(20.0))
                .text_color(self.palette.muted)
                .child(day),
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

  fn changes_filters(&self, cx: &Context<Self>) -> Div {
    let log = &self.docs.changes;
    let palette = &self.palette;
    let count = log.count_line(cx);
    let narrowed = log.finding(cx) != Find::default();
    div()
      .flex()
      .flex_col()
      .child(
        div()
          .flex()
          .flex_wrap()
          .items_center()
          .gap(px(12.0))
          .px(px(20.0))
          .child(self.host_picker(cx))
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
          .gap(px(12.0))
          .px(px(20.0))
          .pt(px(10.0))
          .child(
            div()
              .id("changes-count")
              .role(Role::Status)
              .aria_label(count.clone())
              .text_color(palette.muted)
              .min_w(px(200.0))
              .flex_1()
              .child(count)
              .test_support(),
          )
          .when(narrowed, |line| {
            line.child(
              button("changes-reset", "Show everything", palette)
                .on_click(cx.listener(|this, _, window, cx| {
                  let log = &mut this.docs.changes;
                  log.kind = Kind::All;
                  log.stop_search(window, cx);
                  this.pick_host(None, window, cx);
                }))
                .child("Show everything")
                .test_support(),
            )
          }),
      )
  }

  fn changes_item(&self, index: usize, cx: &Context<Self>) -> AnyElement {
    let log = &self.docs.changes;
    let palette = &self.palette;
    let frame = div().w_full().px(px(24.0));
    let part = div().w_full().max_w(px(1312.0)).mx_auto();
    let body = if index == 0 {
      part
        .flex()
        .flex_col()
        .gap(px(12.0))
        .pt(px(24.0))
        .track_focus(log.page.top())
        .child(heading("Changes", 16.0, palette))
        .child(
          div()
            .text_color(palette.muted)
            .child("What changed on every host and in the whole lab, newest first."),
        )
        .when(self.settings.docs().is_none(), |head| {
          head.child(self.docs_first_use(cx))
        })
        .child(
          panel(palette)
            .border_b_0()
            .py(px(12.0))
            .when(self.settings.docs().is_some(), |head| {
              head.child(self.changes_filters(cx))
            }),
        )
    } else if index > log.page.rows().len() {
      part.pb(px(24.0)).child(
        panel(palette)
          .border_t_0()
          .px(px(20.0))
          .py(px(12.0))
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
      part.child(
        panel(palette)
          .border_y_0()
          .child(self.log_row(LogPlace::Changes, index - 1, cx)),
      )
    };
    frame.child(body).into_any_element()
  }
}

#[derive(Clone, Default)]
pub(super) struct Round {
  folder: Option<PathBuf>,
  logs: BTreeMap<LogOf, Read>,
  order: Vec<LogOf>,
}

pub(super) fn name(of: &LogOf) -> SharedString {
  match of {
    LogOf::Host(host) => host.clone().into(),
    LogOf::Lab => "The whole lab".into(),
  }
}
