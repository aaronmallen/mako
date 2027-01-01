use pretty_assertions::assert_eq;

use super::*;

const ROWS: &str = "graphs = [[['cpu', 'gpu', 'memory', 'disk'], ['network']], [['latency'], ['load']]]\n";

#[test]
fn it_keeps_a_choice_made_outside_mako() {
  const CHILD: &str = "MAKO_TEST_GRAPH_TITLES";
  if std::env::var_os(CHILD).is_none() {
    let name = std::thread::current().name().unwrap().to_owned();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
      .args(["--exact", &name])
      .env(CHILD, "1")
      .env("MAKO_GRAPH_TITLES", "false")
      .output()
      .unwrap();
    let said = String::from_utf8_lossy(&child.stdout);
    assert!(child.status.success() && said.contains("1 passed"), "{said}");
    return;
  }
  let mut stage = Stage::new(hosts());
  stage.press(&["o"]);
  stage.turn_options(OptionsPage::Graphs);
  assert_eq!(
    stage.label("graph_titles-outside").as_deref(),
    Some("Set outside Mako, by MAKO_GRAPH_TITLES")
  );
  stage.save("titles-outside");
  stage.click("Graph titles: On");
  assert!(!stage.monitor.settings().graph_titles());
}

#[test]
fn it_leaves_the_titles_of_graphs_out() {
  for mode in [Mode::Dark, Mode::Light] {
    let mut stage = super::graph_sizes::page(1360.0, 1600.0, ROWS);
    stage.turn_theme(mode);
    let parts = ["tabs-CPU", "GPU", "Network", "chart-CPU", "chart-Load"];
    let shown = |stage: &mut Stage| parts.map(|part| stage.shows(part));
    let widths = |stage: &mut Stage| ["CPU", "Network"].map(|tab| stage.area(tab).size.width);
    let (before, graph) = (widths(&mut stage), stage.area("chart-Network"));
    assert_eq!(shown(&mut stage), [true; 5]);
    assert!(stage.shows("about-Network") && !stage.shows("about-CPU"));
    stage.press(&["o"]);
    stage.turn_options(OptionsPage::Graphs);
    stage.save(&format!("titles-option-{mode:?}"));
    stage.click("Graph titles: Off");
    assert!(!stage.monitor.settings().graph_titles());
    stage.press(&["m"]);
    // Only the icon stays of a graph that is alone, in a box of the same size. So does each tab.
    assert_eq!(shown(&mut stage), [true; 5]);
    assert!(!stage.shows("about-Network"));
    let after = widths(&mut stage);
    assert!(after[0] == px(56.0) && before[0] > px(80.0), "{before:?} {after:?}");
    assert!(after[1] == px(44.0) && before[1] > px(80.0), "{before:?} {after:?}");
    assert_eq!(stage.area("chart-Network"), graph);
    // A screen reader still hears the names.
    assert_eq!(stage.label("Network").as_deref(), Some("Network"));
    assert_eq!(
      stage.label("graph-CPU").as_deref(),
      Some("CPU usage. Total busy time per host")
    );
    stage.save(&format!("titles-off-{mode:?}"));
    // Tabs and icons still go to other places.
    stage.drag("Load", "Left: Latency", "");
    assert_eq!(
      stage.monitor.settings().overview().rows()[1],
      [[mako_model::Metric::Load], [mako_model::Metric::Latency]]
    );
    stage.drag("GPU", "Above: CPU", "");
    assert_eq!(stage.monitor.settings().overview().rows().len(), 3);
    assert!(stage.label("graph-GPU").unwrap().starts_with("GPU usage. "));
    // The same after a start, and then on again.
    stage.press(&["o"]);
    stage.click("Graph titles: On");
    stage.press(&["m"]);
    assert!(stage.shows("about-Network"));
  }
}
