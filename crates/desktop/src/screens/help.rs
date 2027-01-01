use std::rc::Rc;

use gpui_kit::{
  App, Context, Div, FocusHandle, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement,
  Styled, TestSupportExt, div, px, relative,
};
use mako_config::SourceType;
use mako_updater::Updater;

use crate::{
  app::Mako,
  markdown::View,
  news::News,
  ui::{
    self, badge, button, link_button, open_page,
    section::{page_title, panel, panel_header, panel_title},
    signs::arrows,
    table, wrapping,
  },
};

/// What changed in every version. It is part of the program, so Help needs neither a file nor a network.
const CHANGELOG: &str = include_str!("../../../../CHANGELOG.md");
const CHANGELOG_PAGE: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/src/branch/main/CHANGELOG.md");

const KEYS: [(&str, &str, &str); 38] = [
  ("Up and Down", "Select a host, or scroll", "Anywhere"),
  ("Page Up, Page Down, Home and End", "Move the page", "Anywhere"),
  (
    "Enter",
    "Open the selected host. On a button or a fold, press it",
    "Overview, anywhere",
  ),
  (
    "Tab, then Space or Enter",
    "Hide or show the line of a host above the graphs",
    "Overview",
  ),
  ("Esc", "Close the list of more hosts", "Overview"),
  (
    "Point at a graph",
    "See the values of that time. On Overview, all graphs follow",
    "Overview and host view",
  ),
  (
    "Point at a host, or Tab to it",
    "Its line stands out in every graph. Point at its name above the graphs or its row under them",
    "Overview",
  ),
  (
    "Drag the name of a graph or a panel",
    "Move it beside, above or under another",
    "Overview and host view",
  ),
  (
    "Drop it on the middle of another",
    "Put both in one box, each behind a tab",
    "Overview and host view",
  ),
  (
    "Left, Right, Home and End, on a tab",
    "Open another tab of the same row",
    "Anywhere",
  ),
  (
    "Tab, then Up, Down, Home, End or Enter",
    "Make a row of graphs taller or lower. Shift goes faster, Enter gives the normal height and Esc the one from before",
    "Overview and host view",
  ),
  (
    "Left and Right, on the line under a row",
    "Go to the lines between its graphs. There, Left and Right change the widths, and Up or Down goes back",
    "Overview and host view",
  ),
  ("Esc or m", "Back to the overview", "Anywhere"),
  ("u", "Open Lookup, the containers and ports of every host", "Anywhere"),
  ("t", "Open Changes, what changed on every host", "Anywhere"),
  ("a", "Alerts, and the watcher that sends them", "Anywhere"),
  ("s", "Servers", "Anywhere"),
  ("o or F2", "Options", "Anywhere"),
  ("? or F1", "Help", "Anywhere"),
  ("Space", "Pause or resume. On a button or a fold, press it", "Anywhere"),
  (
    "+ and -",
    "Make the redraw time longer or shorter by 100 ms. Hold it to go faster",
    "Anywhere",
  ),
  ("d", "Switch between the live panels and the docs", "Host view"),
  (
    "1 to 8",
    "Show or hide a panel. Bring one behind a tab to the front",
    "Host view",
  ),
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
    "Docs of a host, Changes",
  ),
  (
    "j and k, or Up and Down",
    "Next or previous entry of the change log",
    "Docs of a host, Changes",
  ),
  ("w", "Add an entry to the change log", "Docs of a host, Changes"),
  ("c", "Comment on an entry of the change log", "Docs of a host, Changes"),
  ("g", "Go to a day in the change log", "Docs of a host, Changes"),
  (
    "/ or f",
    "Find in the software, in the change log or in Lookup",
    "Docs of a host, Changes, Lookup",
  ),
  ("Tab", "Move between buttons and fields", "Anywhere"),
  ("q", "Quit", "Anywhere"),
];

const SOURCES: [(SourceType, &str); 4] = [
  (
    SourceType::Local,
    "Mako reads the computer it runs on directly, at the redraw time you pick. Nothing to install and no address to give.",
  ),
  (
    SourceType::TrueNas,
    "Mako signs in to the TrueNAS API over a WebSocket and reads live stats and apps, every 2 seconds at most.",
  ),
  (
    SourceType::Agent,
    "A small agent on the host pushes stats every second, and faster while you look at its host with a shorter redraw \
     time. It keeps recent history while Mako is closed. Without your approval it shows only the basics: CPU, GPU, \
     memory, disk, network, load and temperatures. Approval opens its processes, hardware, software, containers, open \
     ports and change log, faster readings, and updates from Mako. On Servers, press “Not approved” in the row of the host, \
     then “Ask for approval”, and run mako-agent approve on the host.",
  ),
  (
    SourceType::Ssh,
    "For hosts with no agent, Mako logs in over SSH and polls each second while the host shows, and faster with a \
     shorter redraw time, as far as the host manages. A Mac takes longer. History has gaps while Mako is closed.",
  ),
];

/// What Help shows of the version that runs.
pub struct HelpScreen {
  /// Whether every change shows, when there are many.
  is_open: bool,
  /// The changes of the version that runs. Absent when the changelog says nothing about it.
  pub(crate) news: Option<News>,
  /// The heading of the changes.
  title: FocusHandle,
}

impl HelpScreen {
  pub fn new(cx: &App) -> Self {
    Self {
      is_open: false,
      news: News::read(CHANGELOG, Updater::VERSION),
      title: cx.focus_handle(),
    }
  }

  pub(crate) const fn leave(&mut self) {
    self.is_open = false;
  }

  pub(crate) const fn title(&self) -> &FocusHandle {
    &self.title
  }
}

impl Mako {
  pub(crate) fn render_help(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let section =
      |title: &'static str| panel(palette).child(panel_header(palette).child(panel_title(None, title, palette)));
    let sources = SOURCES.map(|(source, text)| {
      div()
        .flex()
        .flex_wrap()
        .gap(ui::gap::GROUP)
        .items_start()
        .child(badge(source.to_string(), palette.source(source)))
        .child(div().flex_1().min_w(palette.text_width(320.0)).max_w_full().child(text))
        .id(gpui_kit::SharedString::from(format!("source {source}")))
        .aria_label(text)
        .role(Role::Paragraph)
        .test_support()
    });
    let line = |row: Div, key: Div, action: &'static str, place: Div| {
      row
        .child(table::cell(0.26, 20.0, 12.0).child(key))
        .child(table::cell(0.48, 12.0, 12.0).child(action))
        .child(table::cell(0.26, 12.0, 20.0).child(place))
    };
    div()
      .flex()
      .flex_col()
      .gap(ui::gap::SECTION)
      .child(page_title("Help", palette))
      .children(self.help.news.as_ref().map(|news| self.whats_new(news, cx)))
      .child(
        section("How hosts report").child(
          div()
            .flex()
            .flex_col()
            .gap(ui::gap::ROW)
            .line_height(relative(1.4))
            .px(ui::gap::EDGE)
            .py(ui::gap::GROUP)
            .children(sources),
        ),
      )
      .child(
        section("Keys and mouse").child(
          crate::scroll::Across::new(
            "keys-bar",
            div().id("keys").child(
              div()
                .line_height(relative(1.4))
                .min_w(palette.text_width(492.0))
                .child(line(
                  table::head(palette),
                  div().child("Key or mouse"),
                  "Action",
                  div().child("Where"),
                ))
                .children(KEYS.map(|(key, action, place)| {
                  line(
                    table::row(palette).py(ui::gap::WORD),
                    div().text_color(palette.accent_ink).child(key),
                    action,
                    div().text_color(palette.muted).child(place),
                  )
                })),
            ),
          )
          .foot(),
        ),
      )
  }

  /// What changed in the version that runs.
  fn whats_new(&self, news: &News, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let is_open = self.help.is_open;
    let version = format!("Mako {}, the version you run", news.version);
    let document = news.start.as_ref().filter(|_| !is_open).unwrap_or(&news.whole);
    let view = View {
      drawings: None,
      copied: None,
      id: "news",
      // An entry of the changelog holds no block of code.
      on_copy: Rc::new(|_, _, _| {}),
      palette,
    };
    let title = panel_title(None, "What's New", palette)
      .id("whats-new")
      .aria_label("What's New")
      .aria_level(2)
      .focus_visible(Styled::underline)
      .role(Role::Heading)
      .test_support()
      .track_focus(&self.help.title);
    let about = div()
      .id("news-version")
      .aria_label(format!("{version}, {}", news.date))
      .flex()
      .flex_wrap()
      .min_w(px(0.0))
      .max_w_full()
      .gap_x(ui::gap::GROUP)
      .role(Role::Paragraph)
      .child(div().max_w_full().child(version))
      .child(div().text_color(palette.muted).child(news.date.clone()))
      .test_support();
    let more = news.start.is_some().then(|| {
      let label = if is_open {
        "Show fewer".to_owned()
      } else {
        format!("Show all {} changes", news.changes)
      };
      wrapping(button("news-more", label.clone(), palette), label, self.text_scale)
        .aria_expanded(is_open)
        .on_click(cx.listener(|this, _, _, cx| {
          this.help.is_open = !this.help.is_open;
          cx.notify();
        }))
        .test_support()
    });
    let all = link_button("all-versions", "All versions, opens in your browser", palette)
      .on_click(|_, _, cx| open_page(CHANGELOG_PAGE, cx))
      .role(Role::Link)
      .child(div().underline().child("All versions"))
      .child(arrows("↗", palette.accent_ink))
      .test_support();
    panel(palette)
      .child(
        panel_header(palette)
          .gap_x(ui::gap::GROUP)
          .gap_y(ui::gap::TIGHT)
          .child(title)
          .child(about),
      )
      .child(
        div()
          .flex()
          .flex_col()
          .gap(ui::gap::ROW)
          .min_w(px(0.0))
          .px(ui::gap::EDGE)
          .py(ui::gap::GROUP)
          .child(view.render(document, document.len()))
          .child(
            div()
              .flex()
              .flex_wrap()
              .gap_x(ui::gap::EDGE)
              .gap_y(ui::gap::WORD)
              .items_center()
              .children(more)
              .child(all),
          ),
      )
  }
}
