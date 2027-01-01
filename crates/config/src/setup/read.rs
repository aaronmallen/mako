use std::{collections::HashSet, io::Read, path::Path};

use mako_model::{Item, ListKind, Metric, check_name, clean};
use serde_json::Value;

use super::*;

const LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum Refusal {
  #[error("Mako cannot read the {0} in this setup.")]
  Broken(String),
  #[error("More than one {kind} has the name {name}.")]
  Duplicate { kind: &'static str, name: String },
  #[error("Mako {0} wrote this file. Update Mako first.")]
  Newer(String),
  #[error("This file is not a Mako setup.")]
  NotSetup,
  #[error("Mako could not open the setup: {0}")]
  Open(#[from] std::io::Error),
  #[error("This setup is too large.")]
  TooLarge,
}

/// Reads the bytes of a setup file, and checks each part before anything uses it.
pub fn parse(bytes: &[u8]) -> Result<Export, Refusal> {
  if bytes.len() as u64 > LIMIT {
    return Err(Refusal::TooLarge);
  }
  let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
  let raw: Value = serde_json::from_slice(bytes).map_err(|_| broken("file"))?;
  if raw.get("kind").and_then(Value::as_str) != Some(KIND) {
    return Err(Refusal::NotSetup);
  }
  let mako = raw["mako"].as_str().ok_or_else(|| broken("version"))?;
  if version(mako)? > version(env!("CARGO_PKG_VERSION"))? {
    return Err(Refusal::Newer(clean(mako, 40)));
  }
  for (key, limit) in [
    ("hosts", HOSTS),
    ("rules", ListKind::Rules.most()),
    ("destinations", ListKind::Destinations.most()),
  ] {
    if raw[key].as_array().is_some_and(|items| items.len() > limit) {
      return Err(Refusal::TooLarge);
    }
  }
  let export: Export = serde_json::from_slice(bytes).map_err(|_| bad_part(&raw))?;
  if let Some(themes) = &export.themes {
    themes.check()?;
  }
  let options = &export.options;
  if options.network_maximum.is_some_and(|n| !(1..=999_999).contains(&n))
    || options.panel_order.as_ref().is_some_and(|panels| repeated(panels))
    || options
      .overview
      .as_ref()
      .is_some_and(|layout| !matches_layout(layout, &raw["options"]["overview"]))
    || !matches_sizes(
      &options.graph_sizes,
      options.overview.as_ref(),
      &raw["options"]["graph_sizes"],
    )
  {
    return Err(broken("options"));
  }
  let (mut has_local, mut ids, mut names) = (false, HashSet::new(), HashSet::new());
  for (i, server) in export.hosts.iter().enumerate() {
    let wrong = || broken(&format!("host {}", i + 1));
    // An older file has no Latency and no Load. Mako adds them on read, and the sizes beside it fit without them.
    let layout = server.layout.clone().map(|layout| {
      if json_value(&layout) == raw["hosts"][i]["layout"] {
        return layout;
      }
      layout.as_ref().map(Layout::without_later)
    });
    if server.approval && server.source != SourceType::Agent
      || server.source == SourceType::Local
        && (raw["hosts"][i].get("address").is_some() || server.cpu_name.is_some() || server.interface.is_some())
      || server.panels.as_ref().is_some_and(|panels| repeated(panels))
      || repeated(&server.hidden_panels)
      || layout
        .as_ref()
        .is_some_and(|layout| json_value(layout) != raw["hosts"][i]["layout"])
      || !matches_sizes(
        &server.sizes,
        layout.as_ref().and_then(Option::as_ref),
        &raw["hosts"][i]["sizes"],
      )
    {
      return Err(wrong());
    }
    let host = server.host().map_err(|_| wrong())?;
    if host.name() != &server.name || host.address() != server.address.as_deref().unwrap_or_default() {
      return Err(wrong());
    }
    if !names.insert(&server.name) {
      return Err(duplicate("host", &server.name));
    }
    let is_local = server.source == SourceType::Local;
    if !ids.insert(host.id()) || is_local && has_local {
      return Err(wrong());
    }
    has_local |= is_local;
  }
  let mut destinations = Vec::new();
  for (i, item) in export.destinations.iter().enumerate() {
    let wrong = || broken(&format!("destination {}", i + 1));
    let destination = item.incomplete().checked().map_err(|_| wrong())?;
    if destination.name() != &item.name {
      return Err(wrong());
    }
    check_name(&destination, None, &destinations).map_err(|_| duplicate("destination", &item.name))?;
    destinations.push(Item::new(ItemId::random().map_err(|_| wrong())?, destination));
  }
  let mut rules = Vec::new();
  for (i, item) in export.rules.iter().enumerate() {
    let wrong = || broken(&format!("rule {}", i + 1));
    if raw["rules"][i].get("hosts").is_none()
      || json_value(&item.condition) != raw["rules"][i]["condition"]
      || item.hosts.as_ref().is_some_and(|names| {
        names.len() > HOSTS
          || repeated(names)
          || names
            .iter()
            .any(|name| !export.hosts.iter().any(|host| &host.name == name))
      })
      || item.destinations.len() > destinations.len()
      || repeated(&item.destinations)
      || item
        .destinations
        .iter()
        .any(|name| !export.destinations.iter().any(|dest| &dest.name == name))
    {
      return Err(wrong());
    }
    let rule = mako_model::Rule::new(&item.name, item.condition, RuleHosts::Every, Vec::new(), item.starter);
    if rule.name() != &item.name {
      return Err(wrong());
    }
    rule.check().map_err(|_| wrong())?;
    check_name(&rule, None, &rules).map_err(|_| duplicate("rule", &item.name))?;
    rule.check_starter(None, &rules).map_err(|_| wrong())?;
    rules.push(Item::new(ItemId::random().map_err(|_| wrong())?, rule));
  }
  Ok(export)
}

/// Reads a setup file, and waits for nothing that is no file.
pub fn read(path: &Path) -> Result<Export, Refusal> {
  if !std::fs::metadata(path)?.is_file() {
    return Err(Refusal::NotSetup);
  }
  let file = crate::theme::open(path)?;
  let metadata = file.metadata()?;
  if !metadata.is_file() {
    return Err(Refusal::NotSetup);
  }
  if metadata.len() > LIMIT {
    return Err(Refusal::TooLarge);
  }
  let mut bytes = Vec::new();
  (&file).take(LIMIT).read_to_end(&mut bytes)?;
  if file.metadata()?.len() > LIMIT {
    return Err(Refusal::TooLarge);
  }
  parse(&bytes)
}

fn bad_part(raw: &Value) -> Refusal {
  for key in ["hosts", "destinations", "rules"] {
    let Some(list) = raw[key].as_array() else {
      return broken(key);
    };
    for (i, value) in list.iter().enumerate() {
      let bad = match key {
        "hosts" => Server::deserialize(value).is_err(),
        "rules" => Rule::deserialize(value).is_err(),
        _ => Destination::deserialize(value).is_err(),
      };
      if bad {
        return broken(&format!("{} {}", key.trim_end_matches('s'), i + 1));
      }
    }
  }
  if Options::deserialize(&raw["options"]).is_err() {
    return broken("options");
  }
  broken("file")
}

fn broken(part: &str) -> Refusal {
  Refusal::Broken(part.to_owned())
}

fn duplicate(kind: &'static str, name: &str) -> Refusal {
  Refusal::Duplicate {
    kind,
    name: clean(name, 100),
  }
}

fn json_value(value: &impl Serialize) -> Value {
  serde_json::to_value(value).expect("a layout or condition is JSON")
}

fn matches_layout(layout: &Layout, raw: &Value) -> bool {
  if json_value(layout) == *raw {
    return true;
  }
  // Older exports have all six original tabs. Layout adds Latency on read.
  let mut older = layout.rows().to_vec();
  for graph in older.iter_mut().flatten() {
    graph.retain(|tab| *tab != Metric::Latency);
  }
  json_value(&older) == *raw
}

/// Whether the sizes are as the file has them, and belong to the rows beside them.
fn matches_sizes<T: Copy + Eq + Serialize>(
  sizes: &Option<Vec<SavedSize<T>>>,
  layout: Option<&Layout<T>>,
  raw: &Value,
) -> bool {
  sizes
    .as_ref()
    .is_none_or(|sizes| json_value(sizes) == *raw && layout.map_or(sizes.is_empty(), |layout| layout.fits(sizes)))
}

fn repeated<T: Eq>(items: &[T]) -> bool {
  items.iter().enumerate().any(|(i, item)| items[..i].contains(item))
}

fn version(text: &str) -> Result<[u64; 3], Refusal> {
  let mut parts = text.split('.');
  let mut numbers = [0; 3];
  for n in &mut numbers {
    let part = parts.next().ok_or_else(|| broken("version"))?;
    if part.starts_with('+') || part.len() > 1 && part.starts_with('0') {
      return Err(broken("version"));
    }
    *n = part.parse().map_err(|_| broken("version"))?;
  }
  if parts.next().is_some() {
    return Err(broken("version"));
  }
  Ok(numbers)
}

#[cfg(test)]
mod tests {
  use serde_json::json;

  use super::*;

  const SAVED: &[u8] = include_bytes!("../../tests-data/setup-1.json");

  fn parse(value: &Value) -> Result<Export, Refusal> {
    Export::parse(&serde_json::to_vec(value).unwrap())
  }

  fn saved() -> Value {
    serde_json::from_slice(SAVED).unwrap()
  }

  mod parse {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_checks_each_list_and_names_the_broken_part() {
      for (part, field, value) in [
        ("hosts", "address", json!("user:private@pi.lan")),
        ("hosts", "extra", json!(true)),
        ("hosts", "color", json!("none")),
        ("hosts", "layout", json!([[["cpu", "cpu"]]])),
        ("hosts", "layout", json!([[["cpu"]]])),
        (
          "hosts",
          "layout",
          json!([[["cpu", "gpu", "memory", "storage", "network", "tasks", "fan"]]]),
        ),
        ("hosts", "hidden_panels", json!(["load", "load"])),
        ("hosts", "layout", json!([[["latency"], ["load"]]])),
        ("hosts", "panels", json!(["cpu", "cpu"])),
        ("hosts", "sizes", json!([{"height":300,"row":[["cpu"]]}])),
        ("hosts", "source", json!("ssh")),
        ("destinations", "service", json!({"webhook":{"header":"Bad Name"}})),
        ("destinations", "name", json!("")),
        ("rules", "condition", json!({"host_down":{"minutes":0}})),
        ("rules", "condition", json!({"host_down":{"minutes":5,"extra":true}})),
        ("rules", "hosts", json!(["unknown"])),
        ("rules", "destinations", json!(["unknown"])),
      ] {
        let mut input = saved();
        input[part][0][field] = value;
        let error = parse(&input).unwrap_err();
        assert!(!error.to_string().contains("private"));
        assert!(
          matches!(error, Refusal::Broken(ref what) if what.ends_with(" 1")),
          "{field}: {error}"
        );
      }
    }

    #[test]
    fn it_checks_the_options_before_a_default_can_hide_a_bad_one() {
      for (key, value) in [
        ("network_maximum", json!(0)),
        ("network_maximum", json!(1_000_000)),
        ("clock", json!("bad")),
        ("overview", json!([[["cpu"]]])),
        ("panel_order", json!(["gpu", "gpu"])),
        ("unknown", json!(true)),
        ("area_overlay", json!("no")),
        ("graph_titles", json!("no")),
        ("graph_sizes", json!("tall")),
        ("graph_sizes", json!([{"height":0,"row":[["cpu"]]}])),
        ("graph_sizes", json!([{"height":300,"row":[["cpu"]]}])),
        ("graph_sizes", json!([{"height":300,"row":[["cpu","fan"]]}])),
      ] {
        let mut input = saved();
        input["options"][key] = value;
        assert!(matches!(parse(&input), Err(Refusal::Broken(_))), "{key}");
      }
    }

    #[test]
    fn it_checks_themes_and_their_colors() {
      let mut file = saved();
      for (name, colors) in [
        ("../north", serde_json::json!({})),
        ("CON", serde_json::json!({})),
        ("mako-dark", serde_json::json!({"mako-dark":{"main_bg":1}})),
        ("sea", serde_json::json!({"sea":{"main_bg":16777216}})),
        ("sea", serde_json::json!({"sea":{"unknown":1}})),
        (
          "sea",
          serde_json::json!({"sea":{"main_bg":1},"sky":{"main_bg":2},"fog":{"main_bg":3}}),
        ),
      ] {
        file["themes"] = serde_json::json!({"dark":name,"light":"sky","colors":colors});
        assert!(matches!(parse(&file), Err(Refusal::Broken(_))));
      }
    }

    #[test]
    fn it_gives_the_version_priority_over_other_bad_fields() {
      let mut input = json!({"kind":KIND,"mako":"99.1.0","hosts":false});
      assert!(matches!(parse(&input),Err(Refusal::Newer(version)) if version == "99.1.0"));
      for bad in ["broken", "", "99.1", "99.01.2", "3.4.5.6"] {
        input["mako"] = json!(bad);
        assert!(matches!(parse(&input), Err(Refusal::Broken(_))));
      }
      assert!(matches!(parse(&json!({"other":1})), Err(Refusal::NotSetup)));
    }

    #[test]
    fn it_reads_an_older_file_and_keeps_an_absent_option_absent() {
      let mut input = saved();
      input["options"].as_object_mut().unwrap().remove("units");
      input["mako"] = json!("26.1.1");
      let options = parse(&input).unwrap().options;
      assert_eq!(options.units, None);
      assert_eq!(options.area_overlay, None);
      // The file has a `graph_style`, which means nothing now.
      assert_eq!(options.graph_smoothing, None);
      assert_eq!(options.overview.unwrap().rows()[0][0], Metric::ALL);
      let mut windows = vec![0xef, 0xbb, 0xbf];
      windows.extend(std::str::from_utf8(SAVED).unwrap().replace('\n', "\r\n").as_bytes());
      assert_eq!(Export::parse(&windows).unwrap(), Export::parse(SAVED).unwrap());
    }

    #[test]
    fn it_reads_what_this_mako_writes() {
      let (settings, setup) = crate::setup::tests::filled();
      let export = Export::new(&settings, &setup, 7).unwrap();
      assert_eq!(Export::parse(&export.bytes().unwrap()).unwrap(), export);
    }

    #[test]
    fn it_gives_latency_and_load_to_a_host_of_an_older_file() {
      use Panel::{Cpu, Latency, Load};

      // The file of 26.12.3 names the panels that show, and no layout.
      let host = parse(&saved()).unwrap().hosts[0].host().unwrap();
      assert_eq!((host.panels(), host.layout()), (Some(vec![Cpu, Latency, Load]), &None));
      let mut input = saved();
      input["hosts"][0]["layout"] = json!([[["network"], ["cpu"]], [["gpu", "memory"]], [["storage"]], [["tasks"]]]);
      input["hosts"][0]["sizes"] = json!([
        {"height": 300, "row": [["network"], ["cpu"]], "shares": [0.75, 0.25]},
        {"row": [["gpu", "memory"]]},
        {"row": [["storage"]]},
        {"row": [["tasks"]]},
      ]);
      let host = parse(&input).unwrap().hosts[0].host().unwrap();
      let layout = host.layout().as_ref().unwrap();
      assert_eq!(layout.rows()[1], [[Latency], [Load]]);
      assert_eq!(
        (
          layout.rows().len(),
          layout.height(0),
          layout.shares(0),
          layout.height(1)
        ),
        (5, Some(300), Some(vec![0.75, 0.25]), None)
      );
    }

    #[test]
    fn it_keeps_which_of_latency_and_load_a_host_hides() {
      use Panel::{Cpu, Latency, Load};

      for shown in [vec![Cpu, Load], vec![Latency], vec![], vec![Cpu, Latency, Load]] {
        let host = Host::new("box", "box.lan", SourceType::Ssh).unwrap();
        let settings = Settings::default()
          .with_host(host.with_panels(Some(shown.clone())))
          .unwrap();
        let export = Export::new(&settings, &ShownSetup::default(), 1).unwrap();
        let read = Export::parse(&export.bytes().unwrap()).unwrap();
        assert_eq!(read.hosts[0].host().unwrap().panels(), Some(shown));
      }
    }

    #[test]
    fn it_refuses_a_cut_or_deep_file() {
      for end in 0..SAVED.trim_ascii_end().len() {
        assert!(Export::parse(&SAVED[..end]).is_err(), "{end}");
      }
      for data in [&[0xff][..], b"\x89PNG", &vec![b'['; 100_000], b"[]"] {
        assert!(Export::parse(data).is_err());
      }
    }

    #[test]
    fn it_refuses_a_second_local_host_or_an_address_for_one() {
      let mut input = saved();
      let local =
        json!({"name":"desk","source":"local","color":"blue","approval":false,"description":"","shows_docs":false});
      input["hosts"].as_array_mut().unwrap().push(local.clone());
      assert!(parse(&input).is_ok());
      input["hosts"][1]["address"] = json!("secret");
      assert!(matches!(parse(&input), Err(Refusal::Broken(_))));
      input["hosts"][1] = local.clone();
      input["hosts"][1]["name"] = json!("other");
      input["hosts"].as_array_mut().unwrap().push(local);
      assert!(matches!(parse(&input), Err(Refusal::Broken(what)) if what == "host 3"));
    }

    #[test]
    fn it_refuses_a_second_rule_from_one_starter() {
      let mut input = saved();
      let mut other = input["rules"][0].clone();
      other["name"] = json!("Other");
      input["rules"].as_array_mut().unwrap().push(other);
      assert!(matches!(parse(&input), Err(Refusal::Broken(_))));
    }

    #[test]
    fn it_refuses_duplicate_names_and_long_lists() {
      for (key, limit) in [("hosts", 200), ("rules", 100), ("destinations", 20)] {
        let mut input = saved();
        let first = input[key][0].clone();
        let mut copy = first.clone();
        if key == "rules" {
          copy["starter"] = Value::Null;
        }
        input[key].as_array_mut().unwrap().push(copy);
        assert!(matches!(parse(&input), Err(Refusal::Duplicate { .. })), "{key}");
        input[key] = Value::Array(vec![first; limit + 1]);
        assert!(matches!(parse(&input), Err(Refusal::TooLarge)));
      }
    }

    #[test]
    fn it_refuses_sizes_that_do_not_fit_their_row() {
      let (settings, setup) = crate::setup::tests::filled();
      let export = json_value(&Export::new(&settings, &setup, 7).unwrap());
      assert!(parse(&export).is_ok());
      for (key, value) in [
        ("height", json!(-1)),
        ("height", json!("tall")),
        ("row", json!([["gpu"], ["cpu"]])),
        ("shares", json!([0.5])),
        ("shares", json!([0.5, 2.0])),
        ("unknown", json!(1)),
      ] {
        for (part, at) in [("options", "/options/graph_sizes/0"), ("host 1", "/hosts/0/sizes/0")] {
          let mut input = export.clone();
          input.pointer_mut(at).unwrap()[key] = value.clone();
          let error = parse(&input).unwrap_err();
          assert!(
            matches!(&error, Refusal::Broken(what) if what == part),
            "{part} {key}: {error}"
          );
        }
      }
    }
  }

  mod read {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_checks_the_file_before_reading_it() {
      let folder = tempfile::tempdir().unwrap();
      let path = folder.path().join("setup.json");
      assert!(matches!(Export::read(folder.path()), Err(Refusal::NotSetup)));
      assert!(matches!(Export::read(&path), Err(Refusal::Open(_))));
      std::fs::File::create(&path).unwrap().set_len(LIMIT + 1).unwrap();
      assert!(matches!(Export::read(&path), Err(Refusal::TooLarge)));
      std::fs::write(&path, SAVED).unwrap();
      assert_eq!(Export::read(&path).unwrap(), Export::parse(SAVED).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn it_refuses_a_pipe_and_a_device_without_waiting() {
      let folder = tempfile::tempdir().unwrap();
      let pipe = folder.path().join("pipe.json");
      assert!(
        std::process::Command::new("mkfifo")
          .arg(&pipe)
          .status()
          .unwrap()
          .success()
      );
      for path in [pipe.as_path(), Path::new("/dev/zero")] {
        assert!(matches!(Export::read(path), Err(Refusal::NotSetup)));
      }
    }
  }
}
