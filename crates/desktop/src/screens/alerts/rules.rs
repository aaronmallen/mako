//! The rules of the watcher, and which of them send nothing.

use std::collections::HashSet;

use gpui_kit::{
  App, Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
  StatefulInteractiveElement, Styled, TestSupportExt, Window, base::A11yDisabledExt, div, prelude::FluentBuilder, px,
  relative,
};
use mako_model::{Condition, Edit, Item, ItemEdit, ItemId, ListKind, Reported, Rule, RuleHosts, ShownHost, Watching};
use mako_monitor::{Shown, WatcherState};

use super::{
  Page,
  form::{Form, Part, Removal},
  hosts::{name, row, tag},
  rows::Rows,
  said,
  starters::Starters,
  words,
};
use crate::{
  app::Mako,
  widget::{button, panel, panel_header, panel_title, text_link},
};

/// How many rules show before the user asks for the rest.
const FOLD: usize = 12;
/// How many names a row lists in full. Of more, it shows one less and a way to the rest.
const NAMES: usize = 4;

impl Mako {
  /// Goes from an open alert to its rule.
  pub(super) fn go_to_rule(&mut self, id: ItemId, window: &mut Window, cx: &mut Context<Self>) {
    let shown = self.alerts.watcher.shown().as_ref();
    let at = shown.and_then(|shown| shown.watching.setup.rules.iter().position(|rule| rule.id() == id));
    let Some(at) = at else {
      return;
    };
    let part = &mut self.alerts.rules;
    part.is_unfolded |= at >= FOLD;
    part.rows.focus(id, window, cx);
    self.alerts.tabs.open(Page::Rules);
    cx.notify();
  }

  pub(super) fn rules_part(
    &self,
    shown: &Shown,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> impl IntoElement + use<> {
    let (palette, part) = (&self.palette, &self.alerts.rules);
    let watching = &*shown.watching;
    let rules = &watching.setup.rules;
    part.rows.move_on(window, cx);
    let notes: Vec<_> = rules
      .iter()
      .map(|rule| Notes::of(rule.value(), watching, &self.settings))
      .collect();
    let silent = notes.iter().filter(|notes| notes.sends_nothing.is_some()).count();
    let mut summary = match (rules.len(), silent) {
      (0, _) => "None yet. Nothing is worth an alert until there is a rule.".to_owned(),
      (1, 0) => "1 rule.".to_owned(),
      (1, _) => "1 rule. It sends nothing.".to_owned(),
      (count, 0) => format!("{count} rules."),
      (count, 1) => format!("{count} rules. 1 sends nothing."),
      (count, silent) => format!("{count} rules. {silent} send nothing."),
    };
    if shown.is_old {
      summary = format!("As of the last contact: {summary}");
    }
    let is_full = rules.len() >= ListKind::Rules.most();
    let can_add = self.can_add_rule(watching);
    let color = if silent == 0 { palette.muted } else { palette.warn };
    let header = panel_header(palette)
      .child(
        panel_title(None, "Rules", palette)
          .id("rules-title")
          .aria_label("Rules")
          .focus_visible(Styled::underline)
          .role(Role::Heading)
          .test_support()
          .track_focus(part.rows.title()),
      )
      .child(
        div()
          .flex_auto()
          .line_height(relative(1.4))
          .w(palette.text_width(200.0))
          .min_w(px(0.0))
          .max_w_full()
          .child(said("rules-summary", summary, color, Role::Status)),
      )
      .children(self.saved_badge(Part::Rules))
      .when(!shown.is_old, |header| {
        header.child(
          button("rules-add", "Add a rule", palette)
            .when(!can_add, |button| button.text_color(palette.muted))
            .when(can_add, |button| {
              button.on_click(cx.listener(|this, _, window, cx| this.add_rule(window, cx)))
            })
            .child("+ Add a rule")
            .test_support()
            .track_focus(&part.add)
            .a11y_disabled(!can_add),
        )
      });
    let lead = if shown.is_old {
      Some("Mako cannot reach the watcher. These are the rules as Mako last knew them. Nothing can be changed now.")
    } else if !watching.can_write {
      Some(
        "The watcher cannot write its file, so no rule can be added, changed or removed now. The top of this page says \
         what to do.",
      )
    } else if is_full {
      Some("The watcher holds 100 rules, which is the most. Remove one to add another.")
    } else {
      None
    };
    let lead = lead.map(|text| {
      div()
        .px(px(20.0))
        .pt(px(14.0))
        .child(said("rules-lead", text, palette.warn, Role::Label))
    });

    let open = self.alerts.form.as_ref().filter(|form| form.part() == Part::Rules);
    let open = open.and_then(Form::item);
    let mut form = self.render_form(Part::Rules, window, cx);
    let is_unfolded = part.is_unfolded
      || rules.iter().skip(FOLD).any(|rule| {
        Some(rule.id()) == open || part.rows.reveal(rule.id()).is_some() || part.rows.has_focus(rule.id(), window, cx)
      });
    let count = if is_unfolded {
      rules.len()
    } else {
      FOLD.min(rules.len())
    };
    // Only the question of a removal stands at its rule, which can go while it stands.
    let is_edit = self.alerts.form.as_ref().is_some_and(Form::is_edit);
    let is_above = is_edit || rules.iter().all(|rule| Some(rule.id()) != open);
    let above = is_above.then(|| form.take()).flatten();
    let rows: Vec<_> = rules
      .iter()
      .zip(notes)
      .take(count)
      .map(|(rule, notes)| {
        let form = if Some(rule.id()) == open { form.take() } else { None };
        self
          .rule_row(rule, notes, shown, cx)
          .children(form.map(|form| div().pt(px(8.0)).child(form)))
      })
      .collect();
    let more = (count < rules.len()).then(|| {
      let label = format!("Show all {} rules", rules.len());
      div().px(px(20.0)).py(px(12.0)).flex().child(
        button("rules-more", label.clone(), palette)
          .max_w_full()
          .whitespace_normal()
          .h_auto()
          .min_h(px(44.0 * self.text_scale.max(1.0)))
          .on_click(cx.listener(|this, _, window, cx| {
            this.alerts.rules.is_unfolded = true;
            // The button goes, so the focus goes on to the first of the new rows.
            let shown = this.alerts.watcher.shown().as_ref();
            let next = shown.and_then(|shown| shown.watching.setup.rules.get(FOLD));
            if let Some(row) = next.and_then(|next| this.alerts.rules.rows.get(next.id())) {
              window.focus(&row.row, cx);
            }
            cx.notify();
          }))
          .child(label)
          .test_support(),
      )
    });
    panel(palette)
      .child(header)
      .children(lead)
      .children(above.map(|form| div().px(px(20.0)).py(px(14.0)).child(form)))
      .children(rows)
      .children(more)
      .children(self.starters_box(shown, window, cx))
  }

  /// The names after "On" or "To" in a row, and a way to the rest when there are many.
  fn names(
    &self,
    rule: &Item<Rule>,
    kind: Names,
    lead: &'static str,
    names: Vec<String>,
    none: &'static str,
    cx: &Context<Self>,
  ) -> impl IntoElement + use<> {
    let (palette, key) = (&self.palette, (rule.id(), kind));
    let is_whole = names.len() <= NAMES || self.alerts.rules.expanded.contains(&key);
    let toggle = (names.len() > NAMES).then(|| {
      let label = if is_whole {
        "Show fewer".to_owned()
      } else {
        format!("and {} more", names.len() + 1 - NAMES)
      };
      let what = match kind {
        Names::Destinations => "destinations",
        Names::Hosts => "hosts",
      };
      let id = SharedString::from(format!("rule-{what}-{}", String::from(rule.id())));
      text_link(id, format!("{label}: {what} of {}", rule.value().name()), palette)
        .aria_expanded(is_whole)
        .on_click(cx.listener(move |this, _, _, cx| {
          let expanded = &mut this.alerts.rules.expanded;
          if !expanded.remove(&key) {
            expanded.insert(key);
          }
          cx.notify();
        }))
        .child(label)
        .test_support()
    });
    let text = match names.as_slice() {
      [] => none.to_owned(),
      names if is_whole => names.join(", "),
      names => names[..NAMES - 1].join(", "),
    };
    div()
      .flex()
      .gap(px(8.0))
      .min_w(px(0.0))
      .child(
        div()
          .flex_none()
          .text_color(palette.muted)
          .w(palette.text_width(28.0))
          .child(lead),
      )
      .child(
        div()
          .flex()
          .flex_1()
          .flex_wrap()
          .gap_x(px(8.0))
          .min_w(px(0.0))
          .child(div().min_w(px(0.0)).child(text))
          .children(toggle),
      )
  }

  fn remove_rule(&mut self, id: ItemId, window: &mut Window, cx: &mut Context<Self>) {
    let Some(shown) = self.alerts.watcher.shown() else {
      return;
    };
    let watching = &*shown.watching;
    let rule = watching.setup.rules.iter().find(|rule| rule.id() == id);
    let (Some(rule), Some(row)) = (rule, self.alerts.rules.rows.get(id)) else {
      return;
    };
    let name = rule.value().name().clone();
    let ends = match alerts_of(watching, id) {
      0 => "It has no open alert.".to_owned(),
      1 => "Its 1 open alert ends, and each destination hears that.".to_owned(),
      count => format!("Its {count} open alerts end, and each destination hears that."),
    };
    let removal = Removal {
      edit: Box::new(|id, version, rules| {
        Edit::Rule(ItemEdit::Remove {
          id,
          rules,
          version,
        })
      }),
      item: format!("the rule “{name}”"),
      question: Box::new(move |_| format!("Remove the rule “{name}”? {ends}")),
      rules: Vec::new(),
    };
    let after = self.alerts.rules.rows.after(&watching.setup.rules, id);
    let form = Form::new(Part::Rules, Some((id, rule.version())), removal, &row.remove, cx).removing(after);
    self.open_alert_form(form, window, cx);
  }

  fn rule_row(
    &self,
    item: &Item<Rule>,
    notes: Notes,
    shown: &Shown,
    cx: &Context<Self>,
  ) -> impl IntoElement + ParentElement + use<> {
    let (palette, watching, id, rule) = (&self.palette, &*shown.watching, item.id(), item.value());
    let number = String::from(id);
    let alerts = alerts_of(watching, id);
    let condition = words::condition(rule.condition(), self.settings.temperature());
    let hosts = match rule.hosts() {
      RuleHosts::Every => vec!["every host, also those added later".to_owned()],
      RuleHosts::Some(_) => watching
        .hosts_of(rule)
        .map(|host| host.value().name().clone())
        .chain(waiting_names(&self.settings, watching, rule.hosts()))
        .collect(),
    };
    let destinations: Vec<_> = rule
      .destinations()
      .iter()
      .filter_map(|id| watching.setup.destinations.iter().find(|item| item.id() == *id))
      .map(|item| format!("{} ({})", item.value().name(), words::service(item.value().service())))
      .chain(
        self
          .settings
          .waiting()
          .destinations
          .iter()
          .filter(|item| rule.destinations().contains(&item.id()))
          .map(|item| format!("{} (not complete)", item.value().name)),
      )
      .collect();
    let count = |names: &[String], what: &str| match names {
      [] => format!("no {what}"),
      [name] => name.clone(),
      names => format!("{} {what}s", names.len()),
    };
    let notes = [
      (notes.sends_nothing, palette.warn, true),
      (notes.fails, palette.warn, false),
      (notes.waiting, palette.warn, false),
      (notes.aside, palette.muted, false),
    ];
    let said = format!(
      "Rule {}. {condition}. On {}. To {}.",
      rule.name(),
      count(&hosts, "host"),
      count(&destinations, "destination")
    );
    let spoken = notes.iter().filter_map(|(note, ..)| note.as_deref());
    let said = spoken.fold(said, |said, note| format!("{said} {note}"));
    let sends_nothing = notes[0].0.is_some();
    let focus = self.alerts.rules.rows.get(id);
    let form = self.alerts.form.as_ref();
    let is_open = form.is_some_and(|form| form.part() == Part::Rules && form.item() == Some(id));
    let can_change = *self.alerts.watcher.state() == WatcherState::Watching && watching.can_write;
    let to_alerts = (alerts > 0).then(|| {
      let label = if alerts == 1 {
        "Show its open alert".to_owned()
      } else {
        format!("Show its {alerts} open alerts")
      };
      let id_of = SharedString::from(format!("rule-alerts-{number}"));
      button(id_of, format!("{label}: rule {}", rule.name()), palette)
        .on_click(cx.listener(move |this, _, window, cx| this.go_to_alerts(id, window, cx)))
        .child(label)
        .test_support()
    });
    let remove = can_change.then(|| {
      let label = format!("Remove the rule {}", rule.name());
      button(SharedString::from(format!("rule-remove-{number}")), label, palette)
        .on_click(cx.listener(move |this, _, window, cx| this.remove_rule(id, window, cx)))
        .child("Remove")
        .test_support()
        .when_some(focus, |button, focus| button.track_focus(&focus.remove))
    });
    let edit = can_change.then(|| {
      let label = format!("Edit the rule {}", rule.name());
      button(SharedString::from(format!("rule-edit-{number}")), label, palette)
        .on_click(cx.listener(move |this, _, window, cx| this.edit_rule(id, window, cx)))
        .child("Edit")
        .test_support()
        .when_some(focus, |button, focus| button.track_focus(&focus.main))
    });
    let has_buttons = !shown.is_old && !is_open && (to_alerts.is_some() || remove.is_some());
    let buttons = has_buttons.then(|| {
      div()
        .flex()
        .flex_wrap()
        .gap(px(8.0))
        .pt(px(4.0))
        .children(edit)
        .children(to_alerts)
        .children(remove)
    });
    let hosts = self.names(item, Names::Hosts, "On", hosts, "no host", cx);
    let destinations = self.names(item, Names::Destinations, "To", destinations, "no destination", cx);
    row(SharedString::from(format!("rule-{number}")), said, palette)
      .relative()
      .children(
        self
          .alerts
          .rules
          .rows
          .reveal(id)
          .map(|hides| self.scroll_into_view(&hides)),
      )
      .when_some(focus, |row, focus| row.track_focus(&focus.row))
      .when(shown.is_old, |row| palette.old(row))
      .child(
        div()
          .flex()
          .flex_wrap()
          .gap_x(px(12.0))
          .gap_y(px(4.0))
          .items_center()
          .min_w(px(0.0))
          .child(name(rule.name(), palette))
          .children(sends_nothing.then(|| {
            tag("sends nothing".into(), palette)
              .border_color(palette.warn)
              .text_color(palette.warn)
          }))
          .children((alerts > 0).then(|| {
            let text = if alerts == 1 {
              "1 open alert".to_owned()
            } else {
              format!("{alerts} open alerts")
            };
            tag(text, palette)
          })),
      )
      .child(div().child(condition))
      .child(hosts)
      .child(destinations)
      .children(
        notes
          .into_iter()
          .filter_map(|(note, color, _)| Some(div().text_color(color).child(note?))),
      )
      .children(buttons)
  }
}

/// The two lists of names in a row.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Names {
  Destinations,
  Hosts,
}

/// Why nothing comes of a rule, or not from every host.
#[derive(Debug, Default, PartialEq)]
struct Notes {
  /// The rule works, and this is good to know.
  aside: Option<String>,
  /// The only destination fails now.
  fails: Option<String>,
  sends_nothing: Option<String>,
  waiting: Option<String>,
}

impl Notes {
  fn of(rule: &Rule, watching: &Watching, settings: &mako_config::Settings) -> Self {
    let hosts: Vec<_> = watching.hosts_of(rule).collect();
    let is_named = matches!(rule.hosts(), RuleHosts::Some(_));
    let condition = rule.condition();
    let cannot: Vec<_> = hosts
      .iter()
      .filter(|host| watching.reports(host.id(), condition) == Reported::No)
      .map(|host| host.value())
      .collect();
    let has_hosts = !hosts.is_empty() || !is_named;
    let waiting = waiting_names(settings, watching, rule.hosts());
    let missing: Vec<_> = settings
      .waiting()
      .destinations
      .iter()
      .filter(|item| rule.destinations().contains(&item.id()))
      .map(|item| item.value().name.as_str())
      .collect();
    let complete: Vec<_> = watching
      .setup
      .destinations
      .iter()
      .filter(|item| rule.destinations().contains(&item.id()))
      .collect();
    let waiting_note = match missing.as_slice() {
      [] => None,
      [one] => Some(format!("{one} is not complete")),
      many => Some(format!("{} are not complete", many.join(" and "))),
    };
    let sends_nothing = match (has_hosts, rule.destinations().is_empty()) {
      (_, false) if !missing.is_empty() && complete.is_empty() => Some(if missing.len() == 1 {
        format!(
          "It sends nothing: its only destination, {}, is not complete. Look at Destinations.",
          missing[0]
        )
      } else {
        "It sends nothing: none of its destinations is complete. Look at Destinations.".into()
      }),
      (_, false) if hosts.is_empty() && !waiting.is_empty() => Some(format!(
        "It sends nothing until {}. Give {} on Servers.",
        if waiting.len() == 1 {
          format!("{} has its key", waiting[0])
        } else {
          format!("{} have their keys", waiting.join(" and "))
        },
        if waiting.len() == 1 { "it" } else { "them" }
      )),
      (false, false) => Some("It sends nothing: it covers no host. Edit it to pick hosts, or “every host”.".to_owned()),
      (false, true) => {
        Some("It sends nothing: it covers no host and has no destination. Edit it to add both.".to_owned())
      }
      (true, true) => Some("It sends nothing: it has no destination. Edit it to pick one.".to_owned()),
      (true, false) if hosts.is_empty() => {
        Some("It sends nothing yet: the watcher watches no host. It covers each one that you add.".to_owned())
      }
      (true, false) if cannot.len() == hosts.len() => Some(format!(
        "It sends nothing: none of its hosts can report this. {}",
        why_not(&cannot, condition)
      )),
      (true, false) => None,
    };
    let aside = (!cannot.is_empty() && cannot.len() < hosts.len())
      .then(|| format!("{} The rule works for the others.", why_not(&cannot, condition)));
    let fails = match rule.destinations().as_slice() {
      [only] => {
        let mut all = watching.setup.destinations.iter();
        let only = all.find(|item| item.id() == *only && watching.is_failing(item.id()));
        only.map(|only| {
          format!(
            "Its only destination, {}, fails now. Alerts from this rule do not arrive. Look at Destinations.",
            only.value().name()
          )
        })
      }
      _ => waiting_note.map(|note| {
        if !complete.is_empty() && complete.iter().all(|item| watching.is_failing(item.id())) {
          let failing = match complete.as_slice() {
            [one] => format!("{} fails", one.value().name()),
            _ => "the others fail".into(),
          };
          format!("It sends nothing now: {note}, and {failing}. Look at Destinations.")
        } else {
          format!("{note}, so nothing goes there yet.")
        }
      }),
    };
    Self {
      aside,
      fails: fails.filter(|_| sends_nothing.is_none()),
      sends_nothing,
      waiting: (!hosts.is_empty() && !waiting.is_empty()).then(|| {
        if waiting.len() == 1 {
          format!(
            "{} waits for its key, so this rule does not watch it yet. Give it on Servers.",
            waiting[0]
          )
        } else {
          format!(
            "{} wait for their keys, so this rule does not watch them yet. Give them on Servers.",
            waiting.join(" and ")
          )
        }
      }),
    }
  }
}

/// What this part holds between two frames.
pub struct RulesPart {
  /// The button that adds a rule.
  pub(super) add: FocusHandle,
  /// The button in the form of a rule that adds a destination.
  pub(super) add_destination: FocusHandle,
  /// The lists that the user opened.
  expanded: HashSet<(ItemId, Names)>,
  is_unfolded: bool,
  pub(super) rows: Rows,
  pub(super) starters: Starters,
}

impl RulesPart {
  pub fn new(cx: &App) -> Self {
    Self {
      add: cx.focus_handle().tab_index(0).tab_stop(true),
      add_destination: cx.focus_handle().tab_index(0).tab_stop(true),
      expanded: HashSet::new(),
      is_unfolded: false,
      rows: Rows::new(cx),
      starters: Starters::new(cx),
    }
  }

  /// Takes in a new list.
  pub fn follow(&mut self, old: Option<&Shown>, new: Option<&Shown>, cx: &App) {
    let rules = |shown: Option<&Shown>| -> Vec<ItemId> {
      let rules = shown.map(|shown| shown.watching.setup.rules.iter());
      rules.into_iter().flatten().map(Item::id).collect()
    };
    self.rows.follow(&rules(old), &rules(new), cx);
  }
}

/// Whether nothing comes of one of the rules.
pub(super) fn is_any_silent(watching: &Watching, settings: &mako_config::Settings) -> bool {
  let mut rules = watching.setup.rules.iter();
  rules.any(|rule| Notes::of(rule.value(), watching, settings).sends_nothing.is_some())
}

fn alerts_of(watching: &Watching, id: ItemId) -> usize {
  watching.alerts.iter().filter(|alert| alert.rule == id).count()
}

fn waiting_names(settings: &mako_config::Settings, watching: &Watching, hosts: &RuleHosts) -> Vec<String> {
  super::hosts::waiting_hosts(settings, watching)
    .filter(|h| match hosts {
      RuleHosts::Every => true,
      RuleHosts::Some(ids) => ids.contains(&h.id()),
    })
    .map(|h| h.name().clone())
    .collect()
}

/// Says which hosts cannot report what a rule needs, and why, with the hosts of one reason together.
fn why_not(hosts: &[&ShownHost], condition: Condition) -> String {
  let mut reasons: Vec<(&'static str, Vec<&str>)> = Vec::new();
  for host in hosts {
    let reason = words::cannot_report(host.source(), condition);
    match reasons.iter_mut().find(|(known, _)| *known == reason) {
      Some((_, names)) => names.push(host.name()),
      None => reasons.push((reason, vec![host.name()])),
    }
  }
  let say = |(reason, names): (&str, Vec<&str>)| format!("{} cannot report this: {reason}.", words::listed(&names));
  reasons.into_iter().map(say).collect::<Vec<_>>().join(" ")
}
