//! A host whose agent answers and takes long to read it.

use pretty_assertions::assert_eq;

use super::*;

#[test]
fn it_says_that_a_host_is_slow_to_read_until_its_next_reading() {
  let mut stage = Stage::new(hosts());
  stage.change_host(2, &Event::Slow);
  for (mode, name) in [(Mode::Dark, "dark"), (Mode::Light, "light")] {
    stage.turn_theme(mode);
    stage.open(Screen::Overview);
    stage.save(&format!("slow-overview-{name}"));
    stage.open(Screen::Servers);
    stage.save(&format!("slow-servers-{name}"));
    stage.open(Screen::Host("media-box".into()));
    stage.save(&format!("slow-host-{name}"));
  }
  assert_eq!(
    stage.label("absence").unwrap(),
    "This host is slow to read. Its agent answers, but has sent no reading for a while. The next one shows here."
  );
  let reading = Snapshot::default().with_at(mako_model::now());
  stage.change_host(2, &Event::Snapshot(Box::new(reading)));
  assert_eq!(stage.label("absence"), None);
}
