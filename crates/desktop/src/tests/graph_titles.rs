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
    let parts = ["CPU", "GPU", "Network", "chart-CPU", "chart-Load"];
    let shown = |stage: &mut Stage| parts.map(|part| stage.shows(part));
    let before = (stage.area("graph-CPU"), stage.area("chart-CPU"));
    assert_eq!(shown(&mut stage), [true; 5]);
    assert_eq!(stage.label("graph-CPU"), None);
    stage.press(&["o"]);
    stage.turn_options(OptionsPage::Graphs);
    stage.save(&format!("titles-option-{mode:?}"));
    stage.click("Graph titles: Off");
    assert!(!stage.monitor.settings().graph_titles());
    stage.press(&["m"]);
    // The box is lower, and its graph as it was.
    let after = (stage.area("graph-CPU"), stage.area("chart-CPU"));
    assert!(after.0.size.height < before.0.size.height);
    assert_eq!(after.1.size, before.1.size);
    assert_eq!(shown(&mut stage), [true; 5]);
    assert_eq!(
      stage.label("graph-CPU").as_deref(),
      Some("CPU usage. Total busy time per host")
    );
    stage.save(&format!("titles-off-{mode:?}"));
    // Tabs still go to other places.
    stage.drag("GPU", "Above: CPU", "");
    assert_eq!(stage.monitor.settings().overview().rows().len(), 3);
    assert!(stage.label("graph-GPU").unwrap().starts_with("GPU usage. "));
    // The same after a start, and then on again.
    stage.press(&["o"]);
    stage.click("Graph titles: On");
    stage.press(&["m"]);
    assert_eq!(stage.label("graph-CPU"), None);
  }
}
