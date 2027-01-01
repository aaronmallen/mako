//! What is installed on a host.

use std::{
  collections::{BTreeMap, BTreeSet},
  sync::Arc,
};

use gpui_kit::{
  AnyElement, App, AppContext, Context, Div, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, Role,
  SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window, component::input::InputState, div,
  prelude::FluentBuilder, relative,
};
use mako_config::SourceType;
use mako_model::{Look, Package, Source};
use mako_monitor::HostState;

use super::DocsState;
use crate::{
  app::Mako,
  format,
  long_page::{self, LongPage},
  palette::Palette,
  ui::{
    self, button,
    empty::empty,
    field::text_input,
    notice::{Tone, notice},
    row,
    section::{panel_header, panel_title},
    table, wrapping,
  },
};

/// How many of the others show at first, and how many more with each press.
const STEP: usize = 100;

impl Mako {
  /// Leads to what runs on this host.
  pub(super) fn software_foot(&self, host: &HostState, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let words = if host.host().source() == SourceType::TrueNas {
      "The Containers switch on Live shows what each container uses right now. Lookup shows which ones exist on every \
       host and what each runs."
    } else {
      "Containers and open ports are on a screen of their own, for all hosts at once."
    };
    let name = host.host().name().clone();
    let label = "Containers and ports of this host";
    let lookup = wrapping(button("software-lookup", label, palette), label, self.text_scale)
      .on_click(cx.listener(move |this, _, window, cx| this.open_lookup(Some(name.clone()), window, cx)))
      .test_support();
    table::row(palette).child(row::row(row::hint(words, palette), lookup, palette).w_full())
  }

  /// What is above the list of software: its title, the search and what could not be read.
  pub(super) fn software_head(&self, host: &HostState, state: &DocsState, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let software = &self.docs.software;
    let shown = &software.shown;
    let head = div().child(panel_header(palette).child(panel_title(None, "Software", palette)));
    if let Some((title, body, goes_live)) = no_list(host, state, shown) {
      let none = empty("no-software", title, body, palette).when(goes_live, |none| {
        none.child(
          button("go-live", "Go to its apps on Live", palette)
            .on_click(cx.listener(|this, _, window, cx| this.show_docs(false, window, cx)))
            .child("Go to its apps on Live")
            .test_support(),
        )
      });
      let none = none.children(state.blank.as_ref().and_then(|_| self.docs_approval(host, cx)));
      return head.child(none.test_support());
    }
    head
      .child(
        panel_header(palette)
          .child(div().text_color(palette.muted).child("Find by name"))
          .child(
            text_input(&software.find, "Find by name", false, palette)
              .flex_1()
              .max_w(palette.text_width(420.0))
              .min_w(palette.text_width(220.0)),
          )
          .child(
            div()
              .id("software-count")
              .aria_label(shown.count.clone())
              .role(Role::Status)
              .text_color(palette.muted)
              .child(shown.count.clone())
              .test_support(),
          ),
      )
      .children((!shown.failures.is_empty()).then(|| {
        let (title, body) = failure_words(shown);
        let label = format!("{title} {body}");
        notice("software-failed", Tone::Warning, title, [body], palette)
          .aria_label(label)
          .mt(ui::gap::GROUP)
          .mx(ui::gap::EDGE)
          .role(Role::Status)
          .test_support()
      }))
      .children(shown.missed.as_ref().map(|query| {
        let text = format!("Nothing installed here has \"{query}\" in its name.");
        empty("software-missed", text.clone(), "", palette)
          .aria_label(text)
          .test_support()
      }))
  }

  pub(super) fn software_row(&self, index: usize, cx: &Context<Self>) -> AnyElement {
    let palette = &self.palette;
    let Some(row) = self.docs.software.page.rows().get(index) else {
      return div().into_any_element();
    };
    match row {
      Row::Columns(_) => columns(
        table::head(palette),
        ["Name", "Version", "From"].map(SharedString::from),
        palette,
      )
      .into_any_element(),
      Row::Group {
        hint,
        label,
        title,
      } => div()
        .id("software-group")
        .aria_label(label.clone())
        .pb(ui::gap::WORD)
        .pt(ui::gap::GROUP)
        .px(ui::gap::EDGE)
        .role(Role::Heading)
        .child(row::words(*title, hint.clone(), palette))
        .test_support()
        .into_any_element(),
      Row::More(label) => table::row(palette)
        .px(ui::gap::EDGE)
        .py(ui::gap::ROW)
        .child(
          button("software-more", label.clone(), palette)
            .on_click(cx.listener(|this, _, _, cx| {
              this.docs.software.step += STEP;
              cx.notify();
            }))
            .child(label.clone())
            .test_support(),
        )
        .into_any_element(),
      Row::Others {
        button: is_open,
        title,
      } => {
        let hint = "Software that came with the system, or that something you chose needed.";
        let words = div()
          .id("software-others")
          .aria_label(title.clone())
          .role(Role::Heading)
          .child(row::words(title.clone(), hint, palette))
          .test_support();
        let open = is_open.map(|is_open| {
          let text = if is_open { "Hide them" } else { "Show them" };
          button("software-open", format!("{text}: {title}"), palette)
            .aria_expanded(is_open)
            .on_click(cx.listener(move |this, _, _, cx| {
              this.docs.software.is_open = !is_open;
              cx.notify();
            }))
            .child(text)
            .test_support()
        });
        table::row(palette)
          .child(row::row(words, div().children(open), palette).w_full())
          .into_any_element()
      }
      Row::Program {
        from,
        name,
        version,
      } => columns(
        table::row(palette),
        [name.clone(), version.clone(), from.clone()],
        palette,
      )
      .id(SharedString::from(format!("program {name} {from}")))
      .aria_label(format!("{name}, {version}, {from}"))
      .role(Role::ListItem)
      .test_support()
      .into_any_element(),
    }
  }
}

/// The versions of each program, by its name in small letters, its name and its source.
type Programs<'a> = BTreeMap<(String, &'a str, &'a str), BTreeSet<&'a str>>;

/// A row of the list.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
  /// The names of the columns, for the chosen software or for the others.
  Columns(bool),
  Group {
    hint: SharedString,
    /// What a screen reader says.
    label: SharedString,
    title: &'static str,
  },
  More(SharedString),
  /// The line that opens the others. It has no button while a search opens them.
  Others {
    button: Option<bool>,
    title: SharedString,
  },
  Program {
    from: SharedString,
    name: SharedString,
    version: SharedString,
  },
}

impl long_page::Row for Row {
  fn is_same(&self, other: &Self) -> bool {
    match (self, other) {
      (
        Self::Program {
          from,
          name,
          ..
        },
        Self::Program {
          from: other_from,
          name: other_name,
          ..
        },
      ) => name == other_name && from == other_from,
      (Self::Columns(chosen), Self::Columns(other)) => chosen == other,
      _ => std::mem::discriminant(self) == std::mem::discriminant(other),
    }
  }
}

/// What one look and one search give.
#[derive(Default)]
struct Shown {
  count: String,
  /// The sources that could not be read, each with why.
  failures: Vec<(String, String)>,
  is_empty: bool,
  /// What the search looked for, when nothing has it.
  missed: Option<String>,
  /// The sources that gave something.
  sources: Vec<String>,
}

pub struct Software {
  find: Entity<InputState>,
  is_open: bool,
  /// The look and the search that the rows are of, and which of the others showed.
  made_from: Option<(Arc<Look>, String, bool, usize)>,
  pub(super) page: LongPage<Row>,
  shown: Shown,
  /// How many of the others show.
  step: usize,
}

impl Software {
  pub fn new(window: &mut Window, cx: &mut Context<Mako>) -> Self {
    let find = cx.new(|cx| InputState::new(window, cx).placeholder("Press / to search"));
    cx.observe(&find, |_, _, cx| cx.notify()).detach();
    Self {
      find,
      is_open: false,
      made_from: None,
      page: LongPage::new(cx),
      shown: Shown::default(),
      step: STEP,
    }
  }

  /// Brings the rows up to date with the last look and the search.
  pub fn follow(&mut self, look: Option<&Arc<Look>>, cx: &App) {
    let Some(look) = look else {
      self.made_from = None;
      self.shown = Shown::default();
      self.page.set_rows(Vec::new());
      return;
    };
    let query = self.find.read(cx).value().trim().to_owned();
    let is_same = self.made_from.as_ref().is_some_and(|(made, asked, is_open, step)| {
      Arc::ptr_eq(made, look) && *asked == query && *is_open == self.is_open && *step == self.step
    });
    if is_same {
      return;
    }
    let (rows, shown) = rows(look.inventory().software(), &query, self.is_open, self.step);
    self.page.set_rows(rows);
    self.shown = shown;
    self.made_from = Some((look.clone(), query, self.is_open, self.step));
  }

  pub fn is_typing(&self, window: &Window, cx: &App) -> bool {
    self.find.focus_handle(cx).is_focused(window)
  }

  pub fn reset(&mut self, window: &mut Window, cx: &mut App) {
    self.is_open = false;
    self.step = STEP;
    self.stop_search(window, cx);
    self.page.reset();
  }

  /// Goes to the search field.
  pub fn search(&self, window: &mut Window, cx: &mut App) {
    self.page.reset();
    self.find.update(cx, |find, cx| find.focus(window, cx));
  }

  pub fn stop_search(&self, window: &mut Window, cx: &mut App) {
    if !self.find.read(cx).value().is_empty() {
      self.find.update(cx, |find, cx| find.set_value("", window, cx));
    }
  }
}

/// Three cells of the table. A long name wraps inside its own.
fn columns(row: Div, [name, version, from]: [SharedString; 3], palette: &Palette) -> Div {
  row
    .line_height(relative(1.4))
    .py(ui::gap::WORD)
    .child(table::cell(0.44, 20.0, 12.0).child(name))
    .child(table::cell(0.36, 12.0, 12.0).child(version))
    .child(table::cell(0.2, 12.0, 20.0).text_color(palette.muted).child(from))
}

fn failure_words(shown: &Shown) -> (String, String) {
  let failures = shown.failures.iter();
  let title: Vec<String> = failures
    .map(|(source, reason)| format!("{source} could not be read: {}", format::sentence(reason)))
    .collect();
  let again = "Mako tries again within the hour.";
  let body = if shown.sources.is_empty() {
    again.to_owned()
  } else {
    format!("What {} gave is below. {again}", shown.sources.join(" and "))
  };
  (title.join(" "), body)
}

/// The words in the place of the list, and whether the apps of this host are on its live page.
fn no_list(host: &HostState, state: &DocsState, shown: &Shown) -> Option<(String, String, bool)> {
  let is_known = host.look().is_some() || host.last_seen().is_some();
  if host.host().source() == SourceType::TrueNas && is_known {
    return Some((
      "TrueNAS gives no software list".into(),
      "Its apps are on the Live page of this host, with their state and version.".into(),
      true,
    ));
  }
  if let Some((title, body)) = &state.blank {
    return Some((title.clone(), body.clone(), false));
  }
  if !shown.is_empty {
    return None;
  }
  if shown.failures.is_empty() {
    let body = "It reads apt, dnf, pacman, apk, Flatpak and Snap on Linux, apps and Homebrew on macOS, and the list of \
                installed programs on Windows.";
    return Some((
      "Mako sees no installed software on this host".into(),
      body.into(),
      false,
    ));
  }
  let (title, body) = failure_words(shown);
  Some((title, body, false))
}

fn programs(number: usize) -> String {
  format!(
    "{} {}",
    format::count(number),
    if number == 1 { "program" } else { "programs" }
  )
}

/// The rows of a list of software that fit a search. The others show only when the user or the search opens them.
fn rows(sources: &[Source<Package>], query: &str, is_open: bool, step: usize) -> (Vec<Row>, Shown) {
  let mut shown = Shown::default();
  // The programs by name, those that a person chose and the others, with the versions that each source has.
  let mut lists: [Programs; 2] = Default::default();
  let (mut says_choice, mut is_windows) = (false, false);
  for source in sources {
    let from = source_name(source.name());
    if let Some(reason) = source.items().failure() {
      shown.failures.push((from.into(), reason.into()));
    }
    let Some(packages) = source.items().read().filter(|packages| !packages.is_empty()) else {
      continue;
    };
    shown.sources.push(from.into());
    is_windows |= source.name() == "Windows";
    says_choice |= packages.iter().any(|package| package.is_chosen().is_some());
    let chosen = packages.iter().filter(|package| package.is_chosen() == Some(true));
    let chosen: BTreeSet<&str> = chosen.map(|package| package.name().as_str()).collect();
    for package in packages {
      let list = &mut lists[usize::from(!chosen.contains(package.name().as_str()))];
      let versions = list.entry((package.name().to_lowercase(), package.name(), from));
      versions.or_default().extend(package.version().as_deref());
    }
  }
  let is_flat = is_windows || !says_choice;
  let [mut chosen, mut others] = lists;
  if is_flat {
    chosen.append(&mut others);
  }
  let all = (chosen.len(), others.len());
  shown.is_empty = all == (0, 0);
  let wanted = query.to_lowercase();
  chosen.retain(|(name, ..), _| name.contains(&wanted));
  others.retain(|(name, ..), _| name.contains(&wanted));
  let hits = chosen.len() + others.len();
  shown.count = if !query.is_empty() {
    let hits = if hits == 1 {
      "1 hit".into()
    } else {
      format!("{} hits", format::count(hits))
    };
    match (chosen.len(), others.len()) {
      (_, 0) => hits,
      (0, _) => format!("{hits}, all among the others"),
      (_, others) => format!("{hits}, {} of them among the others", format::count(others)),
    }
  } else if is_flat {
    programs(all.0)
  } else {
    format!("{} you chose, {} others", format::count(all.0), format::count(all.1))
  };
  shown.missed = (hits == 0 && !shown.is_empty).then(|| query.to_owned());
  let program = |((_, name, from), versions): (&(String, &str, &str), &BTreeSet<&str>)| Row::Program {
    from: (*from).to_owned().into(),
    name: (*name).to_owned().into(),
    version: versions.iter().copied().collect::<Vec<_>>().join(", ").into(),
  };
  let mut rows = Vec::with_capacity(chosen.len() + 5);
  if !chosen.is_empty() {
    let (title, hint) = if is_windows {
      let hint = "Windows does not say what came along with what, so every program counts as chosen.";
      ("Installed programs", hint.to_owned())
    } else if is_flat {
      let hint = "This host does not say what a person chose, so all of it is in one list.";
      ("Installed software", hint.to_owned())
    } else {
      let hint = format!(
        "What a person asked for by name. From {}, by name.",
        shown.sources.join(" and ")
      );
      ("Software you chose", hint)
    };
    rows.push(Row::Group {
      hint: hint.into(),
      label: format!("{title}, {}", programs(chosen.len())).into(),
      title,
    });
    rows.push(Row::Columns(true));
    rows.extend(chosen.iter().map(program));
  }
  if !others.is_empty() {
    let is_forced = !query.is_empty() && chosen.is_empty();
    let count = format::count(others.len());
    rows.push(Row::Others {
      button: (!is_forced).then_some(is_open),
      title: match (query.is_empty(), others.len()) {
        (true, _) => format!("{count} others"),
        (false, 1) => "1 of the others matches".into(),
        (false, _) => format!("{count} of the others match"),
      }
      .into(),
    });
    if is_open || is_forced {
      rows.push(Row::Columns(false));
      rows.extend(others.iter().take(step).map(program));
      if others.len() > step {
        rows.push(Row::More(format!("Show {STEP} more of {count}").into()));
      }
    }
  }
  (rows, shown)
}

/// The name of a source on the screen.
fn source_name(name: &str) -> &str {
  match name {
    "Applications" => "Apps",
    "Windows" => "Installed programs",
    name => name,
  }
}
