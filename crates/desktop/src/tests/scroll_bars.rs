//! The bars of what scrolls.

use gpui_kit::{Point, point};
use mako_model::{Container, Inventory, Look, Part, Port, Protocol, Reach, Source};
use pretty_assertions::assert_eq;

use super::{
  alert_forms::Lab,
  alerts::{id, watching},
  docs::made,
  notes, *,
};
use crate::screens::alerts::Page;

impl Stage {
  pub(super) fn press_at(&mut self, at: Point<gpui_kit::Pixels>) {
    self.pointer(at, false, true);
    self.release(at);
    self.draw();
  }

  /// Whether this bar is there, and is as wide as it should be.
  fn has_bar(&mut self, id: &str) -> bool {
    self.draw();
    let Some(bar) = self.find(id.into()) else {
      return false;
    };
    let size = bar.bounds().size;
    // The bar of a text field stands in the whole of it.
    assert!(id == "field-bar" || size.width.min(size.height) == px(16.0), "{id}");
    true
  }

  /// Takes hold of the block of an upright bar whose content is at its top, and moves it down by this much.
  fn pull(&mut self, bar: &str, by: f32) -> Point<gpui_kit::Pixels> {
    let start = self.area(bar).origin + point(px(8.0), px(20.0));
    self.pointer(start, false, false);
    self.pointer(start, false, true);
    let end = start + point(px(0.0), px(by));
    self.pointer(end, true, false);
    self.draw();
    end
  }
}

/// A host that runs this many containers.
fn busy(containers: usize) -> Event {
  let container = |index| {
    Container::default()
      .with_name(format!("app-{index:04}"))
      .with_is_running(true)
  };
  let containers = Part::Read((0..containers).map(container).collect());
  let ports = Part::Read(vec![Port::new(22, Protocol::Tcp, Reach::Any)]);
  let inventory = Inventory::default()
    .with_containers(vec![Source::new("docker", containers)])
    .with_ports(ports);
  Event::Look(Ok(Box::new(Look::new(mako_model::now(), inventory))))
}

#[test]
fn it_ends_a_drag_in_a_long_list() {
  let mut stage = Stage::with_size(1200.0, 1400.0, vec![made("box", SourceType::Agent, &[busy(1000)])]);
  stage.press(&["u"]);
  stage.click("lookup more box");
  stage.resize(1200.0, 900.0);
  assert!(stage.has_bar("page-bar"));
  let place = |stage: &mut Stage| stage.read(|mako| mako.lookup.state().scroll_px_offset_for_scrollbar().y);
  let whole = |stage: &mut Stage| stage.read(|mako| mako.lookup.state().max_offset_for_scrollbar().y);
  let far = whole(&mut stage);
  assert!(far > px(30_000.0), "rows that nobody saw count too: {far:?}");
  let start = stage.area("page-bar").origin + point(px(8.0), px(20.0));
  stage.pointer(start, false, false);
  stage.pointer(start, false, true);
  stage.release(start);
  assert_eq!(place(&mut stage), px(0.0), "a press moves nothing");
  let end = stage.pull("page-bar", 200.0);
  let is_held = stage.read(|mako| mako.lookup.state().is_scrollbar_dragging());
  assert!(is_held && place(&mut stage) < px(-5_000.0));
  stage.save("bars-lookup");
  let look = |stage: &mut Stage, event: Event| {
    let mako = stage.mako.clone();
    stage.cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        mako.hosts[0].apply(&event);
        cx.notify();
      });
    });
    stage.draw();
    stage.draw();
  };
  look(&mut stage, busy(1500));
  assert!(whole(&mut stage) > far + px(10_000.0));
  look(&mut stage, busy(2));
  assert!(!stage.has_bar("page-bar"));
  assert!(!stage.read(|mako| mako.lookup.state().is_scrollbar_dragging()));
  stage.release(end);
  look(&mut stage, busy(1000));
  assert!(stage.has_bar("page-bar"));
  assert_eq!(place(&mut stage), px(0.0));
}

#[test]
fn it_ends_a_drag_when_all_fits() {
  let mut stage = Stage::with_size(1360.0, 600.0, hosts());
  let end = stage.pull("page-bar", 60.0);
  assert!(stage.page_offset() > px(0.0));
  stage.resize(1360.0, 2000.0);
  assert!(!stage.has_bar("page-bar"));
  assert_eq!(stage.page_offset(), px(0.0));
  // The button is still down here, and the bar that comes back knows nothing of it.
  stage.resize(1360.0, 600.0);
  assert!(stage.has_bar("page-bar"));
  stage.pointer(end + point(px(0.0), px(60.0)), true, false);
  assert_eq!(stage.page_offset(), px(0.0));
  stage.release(point(px(300.0), px(560.0)));
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Overview);
}

#[test]
fn it_gives_the_page_a_bar_and_changes_no_width() {
  for (mode, name) in [(Mode::Dark, "dark"), (Mode::Light, "light")] {
    let mut stage = Stage::with_size(1360.0, 2000.0, hosts());
    stage.turn_theme(mode);
    assert!(!stage.has_bar("page-bar"));
    let (width, row) = (stage.area("graph-CPU").size.width, stage.legend());
    stage.resize(1360.0, 700.0);
    assert!(stage.has_bar("page-bar"));
    assert_eq!((stage.area("graph-CPU").size.width, stage.legend()), (width, row));
    let (bar, page) = (stage.area("page-bar"), stage.read(|mako| mako.scroll.bounds()));
    assert_eq!((bar.top(), bar.bottom()), (page.top(), page.bottom()));
    assert_eq!(page.right() - bar.right(), px(4.0));
    stage.save(&format!("bars-page-{name}"));
    stage.pointer(bar.origin + point(px(8.0), px(20.0)), false, false);
    stage.save(&format!("bars-page-block-{name}"));
    stage.pointer(bar.center() + point(px(0.0), px(200.0)), false, false);
    stage.save(&format!("bars-page-track-{name}"));
    let end = stage.pull("page-bar", 100.0);
    stage.save(&format!("bars-page-held-{name}"));
    stage.release(end);
    stage.resize(1360.0, 2000.0);
    assert!(!stage.has_bar("page-bar"));
  }
}

#[test]
fn it_keeps_the_width_of_a_list_and_of_a_text_field() {
  let mut lab = Lab::with_size(1360.0, 1400.0);
  let mut list = watching();
  let first = list.setup.hosts[0].clone();
  let row = format!("rule-host-{}", String::from(first.id()));
  lab.stage.turn_to(Page::Rules);
  lab.stage.click("rules-add");
  lab.pick("Hosts", "Some hosts");
  lab.pass("the hosts did not come", |stage| stage.find(row.clone()).is_some());
  assert!(!lab.stage.has_bar("rule-host-bar"));
  let width = lab.stage.area(&row).size.width;
  list.setup.hosts = (1..=30)
    .map(|number| mako_model::Item::new(id(number), first.value().clone()))
    .chain([first.clone()])
    .collect();
  lab.show(list);
  lab.pass("the bar did not come", |stage| stage.has_bar("rule-host-bar"));
  assert_eq!(lab.stage.area(&row).size.width, width);
  lab.stage.save("bars-rule");
  // The wheel moves the page once the list is at its end.
  let offset = lab.stage.page_offset();
  let middle = lab.stage.center("rule-host-list".into());
  lab.stage.turn_wheel(middle, -100.0);
  lab.stage.draw();
  assert_eq!(lab.stage.page_offset(), offset);
  lab.stage.turn_wheel(middle, -9000.0);
  lab.stage.draw();
  assert_eq!(lab.stage.page_offset(), offset);
  lab.stage.turn_wheel(middle, -30.0);
  lab.stage.draw();
  assert_eq!(lab.stage.page_offset(), offset + px(30.0));

  let mut lab = notes::Lab::new(1200.0, Some("word\n"));
  lab.stage.wait("the notes", |stage| stage.shows("edit-notes"));
  lab.stage.press(&["e"]);
  let field = lab.stage.read(|mako| mako.docs.notes_field()).unwrap();
  let words = "word ".repeat(60);
  let mut lines = |count: usize| {
    let window = lab.stage.window;
    let text = vec![words.clone(); count].join("\n");
    let set = |_, window: &mut gpui_kit::Window, cx: &mut gpui_kit::App| {
      field.update(cx, |field, cx| field.set_value(text, window, cx));
    };
    lab.stage.cx.update_window(window, set).unwrap();
    lab.stage.draw();
    let has_bar = lab.stage.has_bar("field-bar");
    let end = lab.stage.cx.update(|cx| {
      let field = field.read(cx);
      (0..words.len() - 1)
        .filter_map(|at| field.range_to_bounds(&(at..at + 1)))
        .map(|letter| letter.right())
        .fold(px(0.0), gpui_kit::Pixels::max)
    });
    (has_bar, end)
  };
  let (few, many) = (lines(1), lines(60));
  assert_eq!((few.0, many.0), (false, true));
  assert_eq!(few.1, many.1);
  lab.stage.save("bars-notes");
  let bar = lab.stage.area("field-bar");
  assert!(many.1 <= bar.right() - px(16.0), "{many:?} under {bar:?}");
}

#[test]
fn it_puts_a_bar_under_a_table_that_is_cut_off() {
  let mut stage = Stage::with_size(1400.0, 1800.0, hosts());
  assert!(!stage.has_bar("hosts-bar"));
  stage.resize(900.0, 1800.0);
  assert!(stage.has_bar("hosts-bar"));
  let (bar, last) = (stage.area("hosts-bar"), stage.area("host-laptop"));
  assert!(bar.top() >= last.bottom() - px(1.0), "{bar:?} covers {last:?}");
  stage.press_at(bar.origin + point(bar.size.width - px(4.0), px(8.0)));
  let moved = stage.area("host-laptop");
  assert!(moved.left() < last.left());
  stage.save("bars-hosts");
  // Up and down over the table is for the page.
  stage.resize(900.0, 600.0);
  let over = stage.area("page-bar").center() - point(px(400.0), px(0.0));
  stage.turn_wheel(over, -5000.0);
  stage.draw();
  let (offset, left) = (stage.page_offset(), stage.area("host-laptop").left());
  let over = point(px(300.0), stage.area("host-pi").center().y);
  stage.turn_wheel(over, 50.0);
  stage.draw();
  assert_eq!(stage.page_offset(), offset - px(50.0));
  assert_eq!(stage.area("host-laptop").left(), left);
  stage.open(Screen::Host("nas-01".into()));
  stage.resize(560.0, 1800.0);
  assert!(stage.has_bar("tasks-bar"));
  stage.resize(1200.0, 1800.0);
  assert!(!stage.has_bar("tasks-bar"));
  stage.open(Screen::Servers);
  stage.resize(700.0, 1800.0);
  assert!(stage.has_bar("servers-bar"));
  stage.save("bars-servers");
}

#[test]
fn it_puts_a_bar_under_code_and_tables_in_notes() {
  let row = "| a long word in a cell | and another long one | and one more of them | and the last one |\n";
  let text = format!(
    "```\n{}\n```\n\n{row}| --- | --- | --- | --- |\n{row}\n```\nshort\n```\n",
    "word ".repeat(80)
  );
  let mut lab = notes::Lab::new(1000.0, Some(&text));
  lab.stage.wait("the notes", |stage| stage.shows("notes 0"));
  assert!(lab.stage.has_bar("notes 0 bar"));
  assert!(lab.stage.has_bar("notes 1 bar"));
  assert!(!lab.stage.has_bar("notes 2 bar"));
  let (code, bar, copy) = (
    lab.stage.area("notes 0"),
    lab.stage.area("notes 0 bar"),
    lab.stage.area("notes 0 copy"),
  );
  assert_eq!(code.bottom(), bar.top());
  assert!(bar.right() <= copy.left());
  lab.stage.save("bars-markdown");
}

#[test]
fn it_scrolls_by_the_block_and_by_the_track() {
  let mut stage = Stage::with_size(1360.0, 700.0, hosts());
  let furthest = stage.read(|mako| mako.scroll.max_offset().y);
  let start = stage.area("page-bar").origin + point(px(8.0), px(20.0));
  stage.pointer(start, false, false);
  stage.pointer(start, false, true);
  stage.release(start);
  assert_eq!(stage.page_offset(), px(0.0), "a press moves nothing");
  let end = stage.pull("page-bar", 50.0);
  let near = stage.page_offset();
  assert!(near > px(0.0) && near < furthest, "{near:?} of {furthest:?}");
  // Outside of the bar it goes on.
  stage.pointer(end + point(px(-300.0), px(4000.0)), true, false);
  assert_eq!(stage.page_offset(), furthest);
  stage.release(end + point(px(-300.0), px(4000.0)));
  let bar = stage.area("page-bar");
  stage.press_at(bar.origin + point(px(1.0), px(2.0)));
  assert_eq!(stage.page_offset(), px(0.0));
  stage.press_at(bar.bottom_right() - point(px(1.0), px(2.0)));
  assert_eq!(stage.page_offset(), furthest);
  stage.press(&["home"]);
  assert_eq!(stage.page_offset(), px(0.0));
}
