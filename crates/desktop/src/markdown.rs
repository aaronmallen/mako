//! Shows Markdown. It loads nothing from the network: a picture shows as words, and a link opens only when somebody
//! presses it.

use std::{cell::Cell, collections::HashMap, ops::Range, rc::Rc, sync::Arc};

use gpui_kit::{
  AnyElement, App, ClipboardItem, Div, FontStyle, FontWeight, HighlightStyle, InteractiveElement, IntoElement,
  ParentElement, Role, SharedString, StatefulInteractiveElement, StrikethroughStyle, Styled, TestSupportExt, Window,
  base::{A11yDisabledExt, SelectableText},
  component::tooltip::Tooltip,
  div,
  prelude::FluentBuilder,
  px, relative,
};
use markdown::{
  ParseOptions,
  mdast::{self, Node},
  to_mdast,
};

use crate::{
  diagram::drawings::{Drawings, Picture},
  palette::Palette,
  scroll,
  widget::{arrows, button, open_page},
};

/// More lists and quotes than this inside each other are no text of a person, and reading them could take forever.
const DEPTH: usize = 40;
/// How large the headings are, from the first level to the sixth.
const HEADINGS: [f32; 6] = [28.0, 24.0, 22.0, 21.0, 21.0, 21.0];
/// From this many bytes on, a text shows as it is: the parser takes seconds for it.
const LARGE: usize = 500_000;
/// More marks than this inside the words of one paragraph are no text of a person either.
const MARKS: usize = 2000;

#[derive(Clone, Debug, Eq, PartialEq)]
enum Block {
  Code(String),
  Diagram(usize, Arc<str>),
  Heading(u8, Vec<Run>),
  /// Each item with its mark.
  List(Vec<(Mark, Vec<Block>)>),
  /// What Mako does not show, in words.
  Note(String),
  Quote(Vec<Block>),
  Rule,
  Table(Vec<Vec<Vec<Run>>>),
  Text(Vec<Run>),
  Whole(String, &'static str),
}

/// What happens once somebody copied a block of code.
type Copied = dyn Fn(&str, &mut Window, &mut App);

/// A text as Mako shows it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Document {
  blocks: Vec<Block>,
}

impl Document {
  /// Reads a text. A long one takes a moment, so do this away from the screen.
  pub fn parse(text: &str) -> Self {
    let whole = || vec![Block::Code(text.into())];
    if text.len() > LARGE || is_tangled(text) {
      let marked = text.lines().any(|line| {
        let rest = line.trim_start_matches(|c: char| c.is_whitespace() || c.is_ascii_digit() || ">-+*.)".contains(c));
        let Some(mark @ ('`' | '~')) = rest.chars().next() else {
          return false;
        };
        let info = rest.trim_start_matches(mark);
        rest.len() - info.len() >= 3
          && info
            .split_whitespace()
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case("mermaid"))
      });
      if marked {
        let reason = if text.len() > LARGE {
          "These notes are too large for Mako to draw their diagrams."
        } else {
          "These notes have too many marks inside each other for Mako to draw their diagrams."
        };
        return Self {
          blocks: vec![Block::Whole(text.into(), reason)],
        };
      }
      return Self {
        blocks: whole(),
      };
    }
    let Ok(Node::Root(root)) = to_mdast(text, &ParseOptions::gfm()) else {
      return Self {
        blocks: whole(),
      };
    };
    let mut reader = Reader {
      diagrams: Cell::default(),
      links: HashMap::new(),
      text,
    };
    root.children.iter().for_each(|node| reader.define(node));
    Self {
      blocks: reader.blocks(&root.children),
    }
  }

  pub fn diagrams(&self) -> Vec<Arc<str>> {
    fn collect(blocks: &[Block], out: &mut Vec<Arc<str>>) {
      for block in blocks {
        match block {
          Block::Diagram(_, source) => out.push(source.clone()),
          Block::Quote(inner) => collect(inner, out),
          Block::List(items) => {
            for (_, inner) in items {
              collect(inner, out);
            }
          }
          _ => {}
        }
      }
    }
    let mut out = Vec::new();
    collect(&self.blocks, &mut out);
    out
  }

  /// The document up to the end of this many items of its lists.
  pub fn first_items(&self, mut count: usize) -> Self {
    let mut blocks = Vec::new();
    for block in &self.blocks {
      if count == 0 {
        break;
      }
      blocks.push(match block {
        Block::List(items) => {
          let items: Vec<_> = items.iter().take(count).cloned().collect();
          count -= items.len();
          Block::List(items)
        }
        block => block.clone(),
      });
    }
    Self {
      blocks,
    }
  }

  /// Whether it holds more than headings.
  pub fn has_words(&self) -> bool {
    self.blocks.iter().any(|block| !matches!(block, Block::Heading(..)))
  }

  /// How many items its lists have.
  pub fn items(&self) -> usize {
    let lists = self.blocks.iter().map(|block| match block {
      Block::List(items) => items.len(),
      _ => 0,
    });
    lists.sum()
  }

  pub const fn len(&self) -> usize {
    self.blocks.len()
  }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mark {
  Dot,
  Number(u32),
  Task(bool),
}

/// Turns what the parser gives into what Mako shows.
struct Reader<'a> {
  diagrams: Cell<usize>,
  /// The targets of links that stand elsewhere in the text.
  links: HashMap<String, String>,
  text: &'a str,
}

impl Reader<'_> {
  fn blocks(&self, nodes: &[Node]) -> Vec<Block> {
    let mut blocks = Vec::new();
    for node in nodes {
      match node {
        Node::Blockquote(quote) => blocks.push(Block::Quote(self.blocks(&quote.children))),
        Node::Code(code)
          if code
            .lang
            .as_deref()
            .is_some_and(|lang| lang.eq_ignore_ascii_case("mermaid")) =>
        {
          let index = self.diagrams.get();
          self.diagrams.set(index + 1);
          blocks.push(Block::Diagram(index, code.value.as_str().into()));
        }
        Node::Code(code) => blocks.push(Block::Code(code.value.clone())),
        Node::Definition(_) => {}
        Node::FootnoteDefinition(note) => {
          let mut inner = self.blocks(&note.children);
          let lead = Run {
            text: format!("[{}] ", note.identifier),
            ..Run::default()
          };
          match inner.first_mut() {
            Some(Block::Text(runs)) => runs.insert(0, lead),
            _ => inner.insert(0, Block::Text(vec![lead])),
          }
          blocks.extend(inner);
        }
        Node::Heading(heading) => self.lines(&heading.children, &mut blocks, |runs| {
          Block::Heading(heading.depth, runs)
        }),
        Node::Html(html) => blocks.push(Block::Note(format!("Raw HTML shows as text: {}", html.value))),
        Node::List(list) => {
          let mut number = list.start.unwrap_or(1);
          let items = list.children.iter().filter_map(|item| {
            let Node::ListItem(item) = item else {
              return None;
            };
            let mark = match item.checked {
              Some(is_done) => Mark::Task(is_done),
              None if list.ordered => Mark::Number(number),
              None => Mark::Dot,
            };
            number = number.saturating_add(1);
            Some((mark, self.blocks(&item.children)))
          });
          blocks.push(Block::List(items.collect()));
        }
        Node::Paragraph(paragraph) => self.lines(&paragraph.children, &mut blocks, Block::Text),
        Node::Table(table) => {
          let rows = table.children.iter().map(|row| {
            let cells = row.children().into_iter().flatten();
            cells
              .map(|cell| {
                let mut runs = Vec::new();
                self.runs(
                  cell.children().map_or(&[], Vec::as_slice),
                  Style::default(),
                  None,
                  &mut runs,
                );
                runs
              })
              .collect()
          });
          blocks.push(Block::Table(rows.collect()));
        }
        Node::ThematicBreak(_) => blocks.push(Block::Rule),
        // What this parser knows and the options leave out.
        node => blocks.push(Block::Text(vec![Run {
          text: self.source(node),
          ..Run::default()
        }])),
      }
    }
    blocks
  }

  /// Notes where the links go that name a line further down.
  fn define(&mut self, node: &Node) {
    if let Node::Definition(mdast::Definition {
      identifier,
      url,
      ..
    }) = node
    {
      self.links.entry(identifier.clone()).or_insert_with(|| url.clone());
    }
    for child in node.children().into_iter().flatten() {
      self.define(child);
    }
  }

  /// Reads the words of a paragraph. A picture in the middle of them gets a block of its own.
  fn lines(&self, nodes: &[Node], blocks: &mut Vec<Block>, block: impl Fn(Vec<Run>) -> Block) {
    let picture = |node: &Node| match node {
      Node::Image(image) => Some((image.alt.clone(), image.url.clone())),
      Node::ImageReference(image) => Some((
        image.alt.clone(),
        self.links.get(&image.identifier).cloned().unwrap_or_default(),
      )),
      _ => None,
    };
    let push = |runs: Vec<Run>, blocks: &mut Vec<Block>| {
      if runs.iter().any(|run| !run.text.trim().is_empty()) {
        blocks.push(block(runs));
      }
    };
    let mut rest = nodes;
    while !rest.is_empty() {
      let at = rest
        .iter()
        .position(|node| picture(node).is_some())
        .unwrap_or(rest.len());
      let mut runs = Vec::new();
      self.runs(&rest[..at], Style::default(), None, &mut runs);
      push(runs, blocks);
      if let Some((alt, url)) = rest.get(at).and_then(picture) {
        let alt = if alt.is_empty() {
          "no description".to_owned()
        } else {
          alt
        };
        blocks.push(Block::Note(format!(
          "Picture: {alt}. Mako loads nothing from the network and shows no pictures. The file points to {url}."
        )));
      }
      rest = rest.get(at + 1..).unwrap_or_default();
    }
  }

  fn runs(&self, nodes: &[Node], style: Style, link: Option<&str>, runs: &mut Vec<Run>) {
    let push = |text: String, style: Style, link: Option<&str>, runs: &mut Vec<Run>| {
      let link = link.map(str::to_owned);
      match runs.last_mut() {
        Some(last) if last.style == style && last.link == link => last.text.push_str(&text),
        _ => runs.push(Run {
          link,
          style,
          text,
        }),
      }
    };
    for node in nodes {
      let children = node.children().map_or(&[][..], Vec::as_slice);
      match node {
        Node::Break(_) => push("\n".into(), style, link, runs),
        Node::Delete(_) => self.runs(
          children,
          Style {
            is_struck: true,
            ..style
          },
          link,
          runs,
        ),
        Node::Emphasis(_) => self.runs(
          children,
          Style {
            is_italic: true,
            ..style
          },
          link,
          runs,
        ),
        Node::FootnoteReference(note) => push(format!("[{}]", note.identifier), style, link, runs),
        Node::Html(html) => push(html.value.clone(), style, link, runs),
        Node::Image(image) => push(format!("[Picture: {}]", image.alt), style, link, runs),
        Node::ImageReference(image) => push(format!("[Picture: {}]", image.alt), style, link, runs),
        Node::InlineCode(code) => push(
          code.value.clone(),
          Style {
            is_code: true,
            ..style
          },
          link,
          runs,
        ),
        Node::Link(target) => self.runs(children, style, Some(&target.url), runs),
        Node::LinkReference(target) => {
          self.runs(
            children,
            style,
            self.links.get(&target.identifier).map(String::as_str),
            runs,
          );
        }
        Node::Strong(_) => self.runs(
          children,
          Style {
            is_bold: true,
            ..style
          },
          link,
          runs,
        ),
        // A line break in the source is no break in the text.
        Node::Text(text) => push(text.value.replace('\n', " "), style, link, runs),
        node => push(self.source(node), style, link, runs),
      }
    }
  }

  fn source(&self, node: &Node) -> String {
    let position = node.position();
    let range = position.map(|position| position.start.offset..position.end.offset);
    range
      .and_then(|range| self.text.get(range))
      .unwrap_or_default()
      .to_owned()
  }
}

/// A piece of a line that looks the same from start to end.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Run {
  link: Option<String>,
  style: Style,
  text: String,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Style {
  is_bold: bool,
  is_code: bool,
  is_italic: bool,
  is_struck: bool,
}

/// Draws documents, and gives what it draws names that differ from those of another view.
pub struct View<'a> {
  /// The block of code that was copied last.
  pub copied: Option<&'a str>,
  pub drawings: Option<(&'a Drawings, gpui_kit::WeakEntity<crate::app::Mako>)>,
  pub id: &'static str,
  pub on_copy: Rc<Copied>,
  pub palette: &'a Palette,
}

impl View<'_> {
  /// Draws the first blocks of a document.
  pub fn render(&self, document: &Document, count: usize) -> Div {
    let blocks = document.blocks.iter().take(count).enumerate();
    div()
      .flex()
      .flex_col()
      .gap(px(12.0))
      .line_height(relative(1.45))
      .min_w(px(0.0))
      .text_size(self.palette.text_size(21.0))
      .children(blocks.map(|(index, block)| self.block(block, &index.to_string())))
  }

  fn block(&self, block: &Block, path: &str) -> AnyElement {
    let palette = self.palette;
    let id = SharedString::from(format!("{} {path}", self.id));
    match block {
      Block::Code(code) => self.code(code, id),
      Block::Diagram(index, source) => self.diagram(*index, source, id),
      Block::Heading(level, runs) => {
        let level = usize::from(*level).clamp(1, HEADINGS.len());
        div()
          .id(id)
          .aria_label(plain(runs))
          .aria_level(level)
          .font_weight(FontWeight::BOLD)
          .min_w(px(0.0))
          .mt(px(6.0))
          .role(Role::Heading)
          .text_color(palette.strong)
          .text_size(palette.text_size(HEADINGS[level - 1]))
          .when(level < 3, |heading| {
            heading.border_b_2().border_color(palette.grid).pb(px(4.0))
          })
          .child(self.line(runs, path))
          .test_support()
          .into_any_element()
      }
      Block::List(items) => {
        let items = items.iter().enumerate().map(|(index, (mark, blocks))| {
          let path = format!("{path}.{index}");
          let inner = blocks.iter().enumerate();
          let inner = inner.map(|(index, block)| self.block(block, &format!("{path}.{index}")));
          div()
            .id(SharedString::from(format!("{} {path}", self.id)))
            .flex()
            .gap(px(10.0))
            .role(Role::ListItem)
            .when_some(mark_words(*mark), |item, words| item.aria_label(words))
            .child(self.mark(*mark))
            .child(
              div()
                .flex()
                .flex_1()
                .flex_col()
                .gap(px(4.0))
                .min_w(px(0.0))
                .children(inner),
            )
        });
        div()
          .id(id)
          .flex()
          .flex_col()
          .gap(px(4.0))
          .pl(px(8.0))
          .role(Role::List)
          .children(items)
          .into_any_element()
      }
      Block::Note(text) => div()
        .id(id)
        .aria_label(text.clone())
        .border_2()
        .border_color(palette.line)
        .border_dashed()
        .line_height(relative(1.4))
        .px(px(12.0))
        .py(px(10.0))
        .role(Role::Note)
        .text_color(palette.muted)
        .child(text.clone())
        .test_support()
        .into_any_element(),
      Block::Quote(blocks) => {
        let blocks = blocks.iter().enumerate();
        let blocks = blocks.map(|(index, block)| self.block(block, &format!("{path}.{index}")));
        div()
          .id(id)
          .border_color(palette.line)
          .border_l_4()
          .flex()
          .flex_col()
          .gap(px(8.0))
          .px(px(12.0))
          .py(px(4.0))
          .role(Role::Blockquote)
          .text_color(palette.muted)
          .children(blocks)
          .into_any_element()
      }
      Block::Rule => div().bg(palette.grid).h(px(2.0)).into_any_element(),
      Block::Table(rows) => self.table(rows, id, path),
      Block::Text(runs) => div()
        .id(id)
        .aria_label(plain(runs))
        .min_w(px(0.0))
        .role(Role::Paragraph)
        .child(self.line(runs, path))
        .test_support()
        .into_any_element(),
      Block::Whole(source, reason) if self.drawings.is_some() => self.failure(source, id, reason),
      Block::Whole(source, _) => self.code(source, id),
    }
  }

  fn code(&self, code: &str, id: SharedString) -> AnyElement {
    self.code_box(code, id, true)
  }

  fn code_box(&self, code: &str, id: SharedString, framed: bool) -> AnyElement {
    let palette = self.palette;
    div()
      .bg(palette.ground)
      .when(framed, |block| block.border_2().border_color(palette.grid))
      .flex()
      .gap(px(8.0))
      .items_start()
      .min_w(px(0.0))
      .child(
        div().flex_1().min_w(px(0.0)).child(scroll::Across::new(
          SharedString::from(format!("{id} bar")),
          div()
            .id(id.clone())
            .aria_label(code.to_owned())
            .flex()
            .line_height(relative(1.4))
            .px(px(12.0))
            .py(px(10.0))
            .role(Role::Code)
            .when(palette.face.proportional, |code| {
              code.font_family(crate::widget::TEXT_FONT)
            })
            .text_size(palette.text_size(19.0))
            .whitespace_nowrap()
            .child(div().flex_none().child(SelectableText::new(
              SharedString::from(format!("{id} text")),
              code.to_owned(),
            ))),
        )),
      )
      .child(self.copy(code, id, "Copy this block of code"))
      .into_any_element()
  }

  fn copy(&self, code: &str, id: SharedString, label: &'static str) -> AnyElement {
    let palette = self.palette;
    let is_copied = self.copied == Some(code);
    let (copy, text) = (Rc::clone(&self.on_copy), code.to_owned());
    button(SharedString::from(format!("{id} copy")), label, palette)
      .bg(palette.panel)
      .m(px(6.0))
      .on_click(move |_, window, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        copy(&text, window, cx);
      })
      .px(px(10.0))
      .text_size(palette.text_size(18.0))
      .child(if is_copied { "Copied" } else { "Copy" })
      .test_support()
      .into_any_element()
  }

  fn diagram(&self, index: usize, source: &str, id: SharedString) -> AnyElement {
    let Some((drawings, entity)) = &self.drawings else {
      return self.code(source, id);
    };
    let palette = self.palette;
    let frame = div()
      .min_w(px(0.))
      .flex_none()
      .bg(palette.ground)
      .border_2()
      .border_color(palette.grid);
    let drawing = match drawings.get(index) {
      Some(Ok(drawing)) => drawing,
      Some(Err(error)) => return self.failure(source, id, &error.reason()),
      None => {
        return frame
          .h(px(160.))
          .flex()
          .items_center()
          .justify_center()
          .when(drawings.waiting, |frame| frame.child("Drawing the diagram"))
          .into_any_element();
      }
    };
    let name = [
      drawing.title.as_deref(),
      drawing.description.as_deref(),
      Some(drawing.kind.label()),
      Some("Open at full size"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(". ");
    let scale = drawings.scales[index].clone();
    let hint = match scale.get() {
      s if s < 0.55 => "Too small to read here. Click it for full size",
      s if s < 1. => "Click it for full size",
      _ => drawing.kind.label(),
    };
    let entity = entity.clone();
    let wash = palette.wash;
    let ring = palette.accent_ink;
    let text: Arc<str> = source.into();
    let picture = drawing.clone();
    frame
      .flex()
      .flex_col()
      .child(
        div()
          .id(id.clone())
          .aria_label(name)
          .role(Role::Button)
          .track_focus(&drawings.focus[index])
          .tab_index(0)
          .cursor_pointer()
          .hover(move |s| s.bg(wash))
          .border_2()
          .border_color(drawing.ground)
          .focus_visible(move |s| s.border_color(ring))
          .on_click(move |_, window, cx| {
            let _ = entity.update(cx, |this, cx| {
              this.open_diagram(index, text.clone(), picture.clone(), window, cx)
            });
          })
          .bg(drawing.ground)
          .p(px(14.))
          .child(Picture(drawing.clone(), scale))
          .test_support(),
      )
      .child(
        div()
          .flex()
          .items_center()
          .justify_between()
          .border_t_2()
          .border_color(palette.grid)
          .pl(px(12.))
          .text_size(palette.text_size(18.))
          .gap(px(10.))
          .child(crate::diagram::full::corners(ring))
          .child(div().flex_1().min_w(px(0.)).child(hint))
          .child(self.copy(source, id, "Copy the source of this diagram")),
      )
      .into_any_element()
  }

  fn failure(&self, source: &str, id: SharedString, reason: &str) -> AnyElement {
    let has_source = !source.trim().is_empty();
    div()
      .id(SharedString::from(format!("{id} problem")))
      .role(Role::Group)
      .aria_label("Diagram that does not draw")
      .min_w(px(0.))
      .bg(self.palette.ground)
      .border_2()
      .border_dashed()
      .border_color(self.palette.line)
      .child(
        div()
          .id(SharedString::from(format!("{id} reason")))
          .role(Role::Paragraph)
          .aria_label(reason.to_owned())
          .text_color(self.palette.text)
          .p(px(12.))
          .when(has_source, |message| {
            message.border_b_2().border_dashed().border_color(self.palette.line)
          })
          .child(reason.to_owned())
          .test_support(),
      )
      .when(has_source, |frame| frame.child(self.code_box(source, id, false)))
      .test_support()
      .into_any_element()
  }

  /// One line of text that wraps. With links in it each word is an element, so that the keyboard can reach a link.
  fn line(&self, runs: &[Run], path: &str) -> AnyElement {
    let palette = self.palette;
    if runs
      .iter()
      .all(|run| run.link.is_none() && !(palette.face.proportional && run.style.is_code))
    {
      let mut text = String::new();
      let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
      for run in runs {
        let start = text.len();
        text.push_str(&run.text);
        if run.style != Style::default() {
          highlights.push((start..text.len(), highlight(run.style, palette)));
        }
      }
      let id = SharedString::from(format!("{} {path} text", self.id));
      return SelectableText::new(id, text).highlights(highlights).into_any_element();
    }
    let mut line = div().flex().flex_wrap().min_w(px(0.0));
    for (index, run) in runs.iter().enumerate() {
      if let Some(url) = &run.link {
        line = line.child(self.link(run, url, &format!("{path} link {index}")));
        // A break or a space at the end of the words before it stays with them.
        continue;
      }
      for (row, text) in run.text.split('\n').enumerate() {
        if row > 0 {
          line = line.child(div().w_full());
        }
        let words = text.split_inclusive(' ');
        line = line.children(words.map(|word| styled(div(), run.style, palette).child(word.to_owned())));
      }
    }
    line.into_any_element()
  }

  fn link(&self, run: &Run, url: &str, id: &str) -> AnyElement {
    let palette = self.palette;
    let opens = opens(url);
    let hint = SharedString::from(if opens {
      format!("Opens outside Mako: {url}")
    } else {
      format!("Mako does not open this kind of link: {url}")
    });
    let (ring, target) = (palette.strong, url.to_owned());
    let words = styled(div(), run.style, palette)
      .max_w_full()
      .text_color(if opens { palette.accent_ink } else { palette.muted })
      .child(run.text.clone());
    div()
      .id(SharedString::from(format!("{} {id}", self.id)))
      .aria_description(hint.clone())
      .aria_label(run.text.clone())
      .border_b_2()
      .border_color(if opens { palette.accent_ink } else { palette.muted })
      .flex()
      .max_w_full()
      .role(Role::Link)
      .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
      .child(words)
      .map(|link| {
        if opens {
          link
            .cursor_pointer()
            .focus_visible(move |style| style.border_color(ring))
            .gap(px(4.0))
            .on_click(move |_, _, cx| open_page(&target, cx))
            .tab_index(0)
            .child(arrows("↗", palette.accent_ink).flex_none())
        } else {
          link.border_dashed()
        }
      })
      .test_support()
      .a11y_disabled(!opens)
      .into_any_element()
  }

  fn mark(&self, mark: Mark) -> Div {
    let palette = self.palette;
    let line = div()
      .flex()
      .flex_none()
      .h(crate::widget::scaled(30.0))
      .min_h(px(30.0))
      .items_center();
    match mark {
      Mark::Dot => line.child(div().bg(palette.muted).size(px(6.0))),
      Mark::Number(number) => line.text_color(palette.muted).child(format!("{number}.")),
      Mark::Task(is_done) => line.child(
        div()
          .border_2()
          .border_color(palette.line)
          .flex()
          .items_center()
          .justify_center()
          .line_height(relative(1.0))
          .size(crate::widget::scaled(16.0))
          .text_color(palette.strong)
          .text_size(palette.text_size(18.0))
          .when(is_done, |mark| mark.child("x")),
      ),
    }
  }

  /// A table scrolls sideways inside itself. It is drawn by columns, so that each is as wide as its widest cell.
  fn table(&self, rows: &[Vec<Vec<Run>>], id: SharedString, path: &str) -> AnyElement {
    let palette = self.palette;
    let columns = rows.iter().map(Vec::len).max().unwrap_or_default();
    let empty = Vec::new();
    let columns = (0..columns).map(|column| {
      let cells = rows.iter().enumerate().map(|(row, cells)| {
        let runs = cells.get(column).unwrap_or(&empty);
        div()
          .border_b_2()
          .border_color(palette.grid)
          .h(crate::widget::scaled(42.0))
          .min_h(px(42.0))
          .px(px(12.0))
          .py(px(6.0))
          .text_color(if row == 0 { palette.muted } else { palette.text })
          .whitespace_nowrap()
          .child(self.line(runs, &format!("{path}.{row}.{column}")))
      });
      div().flex().flex_col().flex_none().children(cells)
    });
    let spoken: Vec<String> = rows
      .iter()
      .map(|cells| cells.iter().map(|cell| plain(cell)).collect::<Vec<_>>().join(", "))
      .collect();
    let bar = SharedString::from(format!("{id} bar"));
    let table = div()
      .id(id)
      .aria_label(spoken.join(". "))
      .flex()
      .max_w_full()
      .role(Role::Table)
      .text_size(palette.text_size(19.0))
      .child(
        div()
          .border_2()
          .border_color(palette.grid)
          .flex()
          .flex_none()
          .children(columns),
      );
    scroll::Across::new(bar, table).into_any_element()
  }
}

fn highlight(style: Style, palette: &Palette) -> HighlightStyle {
  HighlightStyle {
    background_color: style.is_code.then(|| palette.wash.into()),
    color: (style.is_bold || style.is_code).then(|| palette.strong.into()),
    font_style: style.is_italic.then_some(FontStyle::Italic),
    font_weight: style.is_bold.then_some(FontWeight::BOLD),
    strikethrough: style.is_struck.then(|| StrikethroughStyle {
      color: None,
      thickness: px(2.0),
    }),
    ..HighlightStyle::default()
  }
}

/// Whether a text has so many marks inside each other that reading it could take forever.
fn is_tangled(text: &str) -> bool {
  let is_lead = |letter: char| letter.is_whitespace() || letter.is_ascii_digit() || ">-+*.)".contains(letter);
  let mut marks = 0;
  for line in text.lines() {
    if line.trim().is_empty() {
      marks = 0;
      continue;
    }
    let rest = line.trim_start_matches(is_lead);
    let lead = &line[..line.len() - rest.len()];
    let is_rule = rest.is_empty()
      && ["-", "*"].iter().any(|mark| {
        lead
          .split_whitespace()
          .all(|part| part.trim_matches(|letter| mark.contains(letter)).is_empty())
      });
    if !is_rule {
      // The mark of a list has a space behind it, unlike the lines of a table that somebody drew.
      let nexts = lead.chars().skip(1).chain([' ']);
      let opens = lead
        .chars()
        .zip(nexts)
        .filter(|(letter, next)| *letter == '>' || ("-+*.)".contains(*letter) && next.is_whitespace()));
      let is_deep = line.len() - line.trim_start().len() > DEPTH * 8;
      if is_deep || opens.count() > DEPTH {
        return true;
      }
    }
    let mut last = ' ';
    for letter in rest.chars() {
      // A mark at the start of a word can open something, and one in the middle or at the end mostly closes it.
      if "*_~[".contains(letter) && !last.is_alphanumeric() {
        marks += 1;
      }
      last = letter;
    }
    if marks > MARKS {
      return true;
    }
  }
  false
}

fn mark_words(mark: Mark) -> Option<&'static str> {
  match mark {
    Mark::Dot | Mark::Number(_) => None,
    Mark::Task(true) => Some("Done"),
    Mark::Task(false) => Some("Not done"),
  }
}

/// Whether Mako opens a link. Any other kind could start a program or show a file of this computer.
fn opens(url: &str) -> bool {
  let url = url.to_ascii_lowercase();
  ["http://", "https://", "mailto:"]
    .iter()
    .any(|kind| url.starts_with(kind))
}

fn plain(runs: &[Run]) -> String {
  runs.iter().map(|run| run.text.as_str()).collect()
}

fn styled(element: Div, style: Style, palette: &Palette) -> Div {
  element
    .when(style.is_bold, |text| {
      text.font_weight(FontWeight::BOLD).text_color(palette.strong)
    })
    .when(style.is_code && palette.face.proportional, |text| {
      text.font_family(crate::widget::TEXT_FONT)
    })
    .when(style.is_code, |text| text.bg(palette.wash).text_color(palette.strong))
    .when(style.is_italic, Styled::italic)
    .when(style.is_struck, Styled::line_through)
}

#[cfg(test)]
mod tests {
  use super::*;

  fn text(text: &str) -> Block {
    Block::Text(vec![Run {
      text: text.into(),
      ..Run::default()
    }])
  }

  mod opens {
    use super::*;

    #[test]
    fn it_opens_only_pages_and_mail() {
      for url in ["https://a.example", "HTTP://a.example", "mailto:me@a.example"] {
        assert!(opens(url), "{url}");
      }
      for url in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "notes.md",
        "smb://nas/x",
        "",
        "https:x",
      ] {
        assert!(!opens(url), "{url}");
      }
    }
  }

  mod parse {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_keeps_only_mermaid_fences_as_diagrams() {
      let doc =
        Document::parse("```MeRmAiD extra\none\n```\n\n> ~~~mermaid\n> two\n> ~~~\n\n- ```mermaid\n  three\n  ```");
      assert_eq!(
        doc.diagrams().iter().map(|s| s.as_ref()).collect::<Vec<_>>(),
        vec!["one", "two", "three"]
      );
      for source in ["```rust\none\n```", "```\none\n```", "    one"] {
        assert_eq!(Document::parse(source).blocks, vec![Block::Code("one".into())]);
      }
    }

    #[test]
    fn it_marks_only_fenced_diagrams_in_notes_too_large_or_tangled_to_parse() {
      for body in ["x".repeat(500_001), "x".repeat(1_040_000), "> ".repeat(45)] {
        for fence in ["```mermaid", "- ~~~MeRmAiD more", "> ``` mermaid"] {
          let source = format!("{body}\n{fence}\nA");
          let doc = Document::parse(&source);
          assert!(matches!(&doc.blocks[..],[Block::Whole(text,_)] if text==&source));
        }
        let source = format!("{body}\n```rust\nmermaid");
        assert_eq!(Document::parse(&source).blocks, vec![Block::Code(source)]);
      }
    }

    #[test]
    fn it_reads_each_part_of_markdown() {
      let source = "## Use\n\nIt **runs** `x`,\nsee [docs][d] or <b>.\n\n[d]: https://a.example\n\n- [x] a\n- [ ] b\n\n\
                    3. c\n\n```sh\nls  -l\n```\n\n| a | b |\n| - | - |\n| 1 | 2 |\n\n> q\n\n---\n\n\
                    See ![the rack](rack.png)\n\n<p>hi</p>\n";
      let run = |text: &str| Run {
        text: text.into(),
        ..Run::default()
      };
      let bold = Style {
        is_bold: true,
        ..Style::default()
      };
      let code = Style {
        is_code: true,
        ..Style::default()
      };
      let cell = |text: &str| vec![run(text)];
      let picture = "Picture: the rack. Mako loads nothing from the network and shows no pictures. The file points to \
                     rack.png.";
      assert_eq!(
        Document::parse(source).blocks,
        [
          Block::Heading(2, vec![run("Use")]),
          Block::Text(vec![
            run("It "),
            Run {
              style: bold,
              ..run("runs")
            },
            run(" "),
            Run {
              style: code,
              ..run("x")
            },
            run(", see "),
            Run {
              link: Some("https://a.example".into()),
              ..run("docs")
            },
            run(" or <b>."),
          ]),
          Block::List(vec![
            (Mark::Task(true), vec![text("a")]),
            (Mark::Task(false), vec![text("b")]),
          ]),
          Block::List(vec![(Mark::Number(3), vec![text("c")])]),
          Block::Code("ls  -l".into()),
          Block::Table(vec![vec![cell("a"), cell("b")], vec![cell("1"), cell("2")]]),
          Block::Quote(vec![text("q")]),
          Block::Rule,
          text("See "),
          Block::Note(picture.into()),
          Block::Note("Raw HTML shows as text: <p>hi</p>".into()),
        ]
      );
    }

    #[test]
    fn it_survives_any_number_of_marks() {
      for part in [">", "- ", "*", "**a ", "[", "![", "1. ", "_a *b ", "> - "] {
        let source = part.repeat(100_000);
        let document = Document::parse(&source);
        assert!(document.len() > 0, "{part}");
      }
      let drawn = format!("{}\n\n+{}\n\na\n", "* ".repeat(100), "----+".repeat(60));
      assert_eq!(Document::parse(&drawn).len(), 3);
      let list = "- **a** and *b*\n".repeat(500);
      assert!(matches!(Document::parse(&list).blocks.as_slice(), [Block::List(items)] if items.len() == 500));
    }
  }
}
