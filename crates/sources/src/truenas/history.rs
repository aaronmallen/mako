use std::collections::BTreeMap;

use mako_model::Interface;
use serde::Deserialize;
use serde_json::json;

use super::{Client, Error, Reading};

const DAY: i64 = 24 * 60 * 60;

#[derive(Deserialize)]
struct Graph {
  data: Vec<Vec<Option<f64>>>,
  legend: Vec<String>,
  name: String,
}

impl Graph {
  fn column(&self, name: &str) -> Option<usize> {
    self.legend.iter().position(|label| label == name)
  }
}

#[derive(Deserialize)]
struct GraphName {
  identifiers: Option<Vec<String>>,
  name: String,
}

#[derive(Default)]
struct Point {
  arc: f64,
  available: Option<f64>,
  reading: Reading,
}

pub async fn load(client: &mut Client, latest: Option<i64>) -> Result<Vec<Reading>, Error> {
  let now = mako_model::now() / 1000;
  let since = latest.map_or(now - 90 * DAY, |latest| (latest / 1000).max(now - 90 * DAY));
  let graphs: Vec<GraphName> = serde_json::from_value(client.call("reporting.graphs", json!([])).await?)?;
  let info = client.call("system.info", json!([])).await?;
  let total = info["physmem"].as_f64().unwrap_or_default();
  let interfaces = graphs
    .into_iter()
    .filter(|graph| graph.name == "interface")
    .flat_map(|graph| graph.identifiers.unwrap_or_default())
    .map(|name| Interface::new(name, 0.0, 0.0))
    .collect();
  let mut wanted: Vec<_> = ["cpu", "memory", "arcsize", "load"]
    .iter()
    .map(|name| json!({"name":name}))
    .collect();
  wanted.extend(
    mako_collector::interfaces(interfaces)
      .iter()
      .map(|interface| json!({"identifier":interface.name(),"name":"interface"})),
  );
  let mut readings = Vec::new();
  for (start, end) in [(since, now - DAY), (since.max(now - DAY), now)] {
    if end - start < 60 {
      continue;
    }
    let query = json!([wanted, {"aggregate":false,"end":end,"start":start}]);
    let graphs = serde_json::from_value(client.call("reporting.get_data", query).await?)?;
    readings.extend(merge(graphs, total));
  }
  Ok(readings)
}

fn merge(graphs: Vec<Graph>, total: f64) -> Vec<Reading> {
  let mut points: BTreeMap<i64, Point> = BTreeMap::new();
  for graph in graphs {
    let Some(time) = graph.column("time") else {
      continue;
    };
    let columns = match graph.name.as_str() {
      "arcsize" => [graph.column("size"), None],
      "cpu" => [graph.column("cpu"), None],
      "interface" => [graph.column("received"), graph.column("sent")],
      "load" => [graph.column("shortterm"), None],
      "memory" => [graph.column("available"), None],
      _ => continue,
    };
    for row in &graph.data {
      let value = |column: Option<usize>| *row.get(column?)?;
      let (Some(at), Some(first)) = (value(Some(time)), value(columns[0])) else {
        continue;
      };
      let at = at as i64 / 10 * 10_000;
      let point = points.entry(at).or_default();
      let reading = point.reading.with_at(at);
      let add = |sum: Option<f64>, kilobits: f64| Some(sum.unwrap_or_default() + kilobits.abs() * 125.0);
      point.reading = match graph.name.as_str() {
        "cpu" => reading.with_cpu(Some(first)),
        "interface" => reading
          .with_download(add(reading.download(), first))
          .with_upload(add(reading.upload(), value(columns[1]).unwrap_or_default())),
        "load" => reading.with_load(Some(first)),
        _ => reading,
      };
      match graph.name.as_str() {
        "arcsize" => point.arc = first,
        "memory" => point.available = Some(first),
        _ => {}
      }
    }
  }
  points
    .into_values()
    .map(|point| {
      let memory = point
        .available
        .filter(|available| *available > 0.0 && total > 0.0)
        .map(|available| ((total - available - point.arc) / total * 100.0).clamp(0.0, 100.0));
      point.reading.with_memory(memory)
    })
    .collect()
}
