use gpui_kit::{Context, Div, IntoElement, ParentElement, Styled, div, px, relative};
use mako_config::SourceType;

use super::overview::{cell, row};
use crate::{
  app::Mako,
  widget::{badge, heading, panel, panel_header},
};

const KEYS: [(&str, &str, &str); 30] = [
  ("Up and Down", "Select a host, or scroll", "Anywhere"),
  ("Page Up, Page Down, Home and End", "Move the page", "Anywhere"),
  ("Enter", "Open the selected host", "Overview"),
  (
    "Tab, then Space or Enter",
    "Hide or show the line of a host above the graphs",
    "Overview",
  ),
  ("Esc", "Close the list of more hosts", "Overview"),
  ("Esc or m", "Back to the overview", "Anywhere"),
  ("u", "Open Lookup, the containers and ports of every host", "Anywhere"),
  ("a", "Alerts, and the watcher that sends them", "Anywhere"),
  ("s", "Servers", "Anywhere"),
  ("o or F2", "Options", "Anywhere"),
  ("? or F1", "Help", "Anywhere"),
  ("Space", "Pause or resume", "Anywhere"),
  ("+ and -", "Change the redraw interval", "Anywhere"),
  ("d", "Switch between the live panels and the docs", "Host view"),
  ("1 to 6", "Show or hide a panel", "Host view"),
  ("b and n", "Previous or next interface", "Host view"),
  ("f or /", "Filter apps or processes", "Host view"),
  ("Left and Right", "Change the sort column", "Host view"),
  ("r", "Reverse the sort", "Host view"),
  ("1 to 3", "Open a part of the docs", "Docs of a host"),
  ("Left and Right", "Previous or next part of the docs", "Docs of a host"),
  ("e", "Write the notes", "Docs of a host"),
  (
    "Ctrl+S or Cmd+S",
    "Save the notes, an entry or a comment",
    "Docs of a host",
  ),
  (
    "j and k, or Up and Down",
    "Next or previous entry of the change log",
    "Docs of a host",
  ),
  ("w", "Add an entry to the change log", "Docs of a host"),
  ("c", "Comment on an entry of the change log", "Docs of a host"),
  ("g", "Go to a day in the change log", "Docs of a host"),
  ("/ or f", "Find in the software or in the change log", "Docs of a host"),
  ("Tab", "Move between buttons and fields", "Anywhere"),
  ("q", "Quit", "Anywhere"),
];

const SOURCES: [(SourceType, &str); 4] = [
  (
    SourceType::Local,
    "Mako reads the computer it runs on directly. Nothing to install and no address to give.",
  ),
  (
    SourceType::TrueNas,
    "Sign in with a TrueNAS username and password and Mako makes its own API key, or paste a key you made. Mako reads \
     live stats and apps from the TrueNAS API.",
  ),
  (
    SourceType::Agent,
    "A small agent on the host pushes stats every second and keeps recent history while Mako is closed. Alerts come \
     from the watcher that Mako runs on this computer, not from the agent.",
  ),
  (
    SourceType::Ssh,
    "For hosts with no agent, Mako logs in over SSH and polls. History has gaps while Mako is closed.",
  ),
];

impl Mako {
  pub(crate) fn render_help(&mut self, _: &mut Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let section =
      |title: &'static str| panel(palette).child(panel_header(palette).child(heading(title, 13.0, palette)));
    let sources = SOURCES.map(|(source, text)| {
      div()
        .flex()
        .flex_wrap()
        .gap(px(16.0))
        .items_start()
        .child(badge(source.to_string(), palette.source(source)))
        .child(div().flex_1().min_w(px(320.0)).child(text))
    });
    let line = |key: Div, action: &'static str, place: Div| {
      row(palette)
        .min_h(px(42.0))
        .child(cell(0.26, 20.0, 12.0).child(key))
        .child(cell(0.48, 12.0, 12.0).child(action))
        .child(cell(0.26, 20.0, 20.0).child(place))
    };
    div()
      .flex()
      .flex_col()
      .gap(px(24.0))
      .child(heading("Help", 18.0, palette))
      .child(
        section("How hosts report").child(
          div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .line_height(relative(1.4))
            .px(px(20.0))
            .py(px(16.0))
            .children(sources),
        ),
      )
      .child(
        section("Keys").child(
          div()
            .text_size(px(19.0))
            .child(
              line(div().child("Key"), "Action", div().child("Where"))
                .border_t_0()
                .text_color(palette.muted),
            )
            .children(KEYS.map(|(key, action, place)| {
              line(
                div().text_color(palette.accent_ink).child(key),
                action,
                div().text_color(palette.muted).child(place),
              )
            })),
        ),
      )
  }
}
