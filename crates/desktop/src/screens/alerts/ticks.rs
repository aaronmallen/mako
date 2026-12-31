//! A list of items to tick, of which another Mako can remove one at any time.

use std::collections::HashMap;

use gpui_kit::{
  App, AppContext, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement, ParentElement, Role, ScrollHandle,
  SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window,
  base::A11yDisabledExt,
  component::input::{Input, InputState},
  div,
  prelude::FluentBuilder,
  px,
};
use mako_model::{Item, ItemId, Named};

use super::said;
use crate::{app::Mako, palette::Palette, scroll, widget::toggled};

/// From more items than this on, a field narrows the list.
const NARROWS: usize = 12;

/// One item to tick.
pub struct Choice {
  pub id: ItemId,
  pub is_bad: bool,
  pub name: String,
  /// What else is good to know about it.
  pub note: String,
}

/// Which items are ticked, and what the list holds between two frames.
pub struct Ticks {
  pub chosen: Vec<ItemId>,
  /// What the watcher said about the list.
  pub error: Option<String>,
  filter: Entity<InputState>,
  /// The names of the ticked ones that went from the watcher.
  gone: Vec<String>,
  rows: HashMap<ItemId, FocusHandle>,
  scroll: ScrollHandle,
  /// The row with the focus that the list scrolled to last.
  seen: Option<ItemId>,
}

impl Ticks {
  pub fn new<T>(chosen: Vec<ItemId>, items: &[Item<T>], window: &mut Window, cx: &mut App) -> Self {
    let mut ticks = Self {
      chosen,
      error: None,
      filter: cx.new(|cx| InputState::new(window, cx).placeholder("Narrow by name")),
      gone: Vec::new(),
      rows: HashMap::new(),
      scroll: ScrollHandle::new(),
      seen: None,
    };
    ticks.know(items, cx);
    for id in &ticks.chosen {
      ticks
        .rows
        .entry(*id)
        .or_insert_with(|| cx.focus_handle().tab_index(0).tab_stop(true));
    }
    ticks
  }

  pub const fn filter(&self) -> &Entity<InputState> {
    &self.filter
  }

  /// Takes in a new list, and unticks what is gone from it.
  pub fn follow<T: Named>(&mut self, old: &[Item<T>], new: &[Item<T>], kept: &[ItemId], cx: &App) {
    let is_there = |id: ItemId| kept.contains(&id) || new.iter().any(|item| item.id() == id);
    let gone = old
      .iter()
      .filter(|item| self.chosen.contains(&item.id()) && !is_there(item.id()));
    self.gone.extend(gone.map(|item| item.value().name().to_owned()));
    self.chosen.retain(|id| is_there(*id));
    self.know(new, cx);
  }

  /// Scrolls to the row that got the focus, which the keyboard can move to one that does not show.
  pub fn look(&mut self, choices: &[Choice], window: &Window, cx: &App) {
    let shown = self.narrowed(choices, cx);
    let at = shown
      .iter()
      .position(|choice| self.rows.get(&choice.id).is_some_and(|row| row.is_focused(window)));
    let focused = at.map(|at| shown[at].id);
    if let Some(at) = at.filter(|_| focused != self.seen) {
      self.scroll.scroll_to_item(at);
    }
    self.seen = focused;
  }

  /// The list, and what happened to it since the form opened. `what` is one item in it, and `of` finds this in the form.
  pub fn render<T: 'static>(
    &self,
    what: &'static str,
    choices: &[Choice],
    owner: (&Entity<T>, fn(&mut T) -> &mut Self),
    is_locked: bool,
    palette: &Palette,
    cx: &Context<Mako>,
  ) -> Div {
    let (form, of) = owner;
    let shown = self.narrowed(choices, cx);
    let filter = (choices.len() > NARROWS).then(|| {
      div()
        .id(SharedString::from(format!("rule-{what}-filter")))
        .bg(palette.ground)
        .border_2()
        .border_color(palette.line)
        .max_w(palette.text_width(560.0))
        .child(
          Input::new(&self.filter)
            .appearance(false)
            .aria_label(format!("Narrow the {what}s by name"))
            .h(crate::widget::scaled(40.0))
            .min_h(px(40.0))
            .text_size(palette.text_size(19.0)),
        )
        .test_support()
    });
    let nothing = shown.is_empty().then(|| {
      div()
        .p(px(12.0))
        .text_color(palette.muted)
        .child(format!("No {what} has that in its name."))
    });
    let rows = shown.into_iter().map(|choice| {
      let (id, form, ring) = (choice.id, form.clone(), palette.strong);
      let is_chosen = self.chosen.contains(&id);
      let color = if choice.is_bad { palette.warn } else { palette.muted };
      let mark = div()
        .border_2()
        .border_color(palette.line)
        .bg(palette.ground)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(crate::widget::scaled(24.0))
        .text_color(palette.strong)
        .when(is_chosen, |mark| mark.child("×"));
      div()
        .id(SharedString::from(format!("rule-{what}-{}", String::from(id))))
        .aria_label(format!("{}, {}", choice.name, choice.note))
        .aria_toggled(toggled(is_chosen))
        .border_2()
        .border_color(palette.panel)
        .flex()
        .focus_visible(move |style| style.border_color(ring))
        .gap(px(12.0))
        .items_center()
        .min_h(px(44.0))
        .min_w(px(0.0))
        .px(px(10.0))
        .py(px(4.0))
        .role(Role::CheckBox)
        .when(!is_locked, |row| {
          row.cursor_pointer().on_click(cx.listener(move |_, _, _, cx| {
            form.update(cx, |form, _| of(form).toggle(id));
            cx.notify();
          }))
        })
        .child(mark)
        .child(
          div()
            .flex()
            .flex_1()
            .flex_wrap()
            .gap_x(px(12.0))
            .min_w(px(0.0))
            .child(
              div()
                .min_w(px(0.0))
                .text_color(palette.strong)
                .child(choice.name.clone()),
            )
            .child(div().min_w(px(0.0)).text_color(color).child(choice.note.clone())),
        )
        .test_support()
        .when_some(self.rows.get(&id), |row, focus| row.track_focus(focus))
        .a11y_disabled(is_locked)
    });
    let rows: Vec<_> = rows.collect();
    let gone = self.gone.iter().enumerate().map(|(index, name)| {
      let text = format!("“{name}” is gone from the watcher since this form opened. It is no longer part of the rule.");
      let id = SharedString::from(format!("rule-{what}-gone-{index}"));
      said(id, text, palette.warn, Role::Status)
    });
    div()
      .flex()
      .flex_col()
      .gap(px(8.0))
      .min_w(px(0.0))
      .children(filter)
      .when(!choices.is_empty(), |list| {
        let rows = div()
          .id(SharedString::from(format!("rule-{what}-list")))
          .flex()
          .flex_col()
          .children(rows)
          .children(nothing);
        list.child(
          scroll::upright(SharedString::from(format!("rule-{what}-bar")), rows, &self.scroll)
            .border_2()
            .border_color(palette.line)
            .max_h(px(360.0)),
        )
      })
      .children(gone)
      .children(self.error.clone().map(|error| {
        let id = SharedString::from(format!("rule-{what}-error"));
        said(id, error, palette.warn, Role::Alert)
      }))
  }

  /// Where the focus goes when something is wrong with the list.
  pub fn start(&self, choices: &[Choice], cx: &App) -> FocusHandle {
    let first = choices.first().and_then(|choice| self.rows.get(&choice.id));
    first.cloned().unwrap_or_else(|| self.filter.focus_handle(cx))
  }

  pub fn toggle(&mut self, id: ItemId) {
    self.error = None;
    if self.chosen.contains(&id) {
      self.chosen.retain(|chosen| *chosen != id);
    } else {
      self.chosen.push(id);
    }
  }

  fn know<T>(&mut self, items: &[Item<T>], cx: &App) {
    for item in items {
      self
        .rows
        .entry(item.id())
        .or_insert_with(|| cx.focus_handle().tab_index(0).tab_stop(true));
    }
  }

  fn narrowed<'a>(&self, choices: &'a [Choice], cx: &App) -> Vec<&'a Choice> {
    let query = if choices.len() > NARROWS {
      self.filter.read(cx).value().trim().to_lowercase()
    } else {
      String::new()
    };
    let hits = choices
      .iter()
      .filter(|choice| choice.name.to_lowercase().contains(&query));
    hits.collect()
  }
}
