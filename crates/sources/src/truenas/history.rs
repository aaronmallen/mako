use std::collections::BTreeMap;

use mako_model::Interface;
use serde::Deserialize;
use serde_json::json;

use super::{Client, Error, Reading};
use crate::agent::is_possible;

const DAY: i64 = 24 * 60 * 60;
/// The shortest time that Mako asks the history of, in seconds.
const SHORTEST: i64 = 60;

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

/// Reads the history since the latest reading. Without the size of the memory, in bytes, no reading says how full it is.
pub async fn load(client: &mut Client, latest: Option<i64>, memory: Option<f64>) -> Result<Vec<Reading>, Error> {
  let now = mako_model::now() / 1000;
  let since = latest.map_or(now - 90 * DAY, |latest| (latest / 1000).max(now - 90 * DAY));
  // Live readings wait for this, and so short a gap gets no history below.
  if now - since < SHORTEST {
    return Ok(Vec::new());
  }
  let graphs: Vec<GraphName> = serde_json::from_value(client.call("reporting.graphs", json!([])).await?)?;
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
    if end - start < SHORTEST {
      continue;
    }
    let query = json!([wanted, {"aggregate":false,"end":end,"start":start}]);
    let graphs = serde_json::from_value(client.call("reporting.get_data", query).await?)?;
    readings.extend(merge(graphs, memory.unwrap_or_default()));
  }
  // The ranges end now by the clock of Mako, so also a NAS whose clock is ahead has no reason to send later ones.
  readings.retain(|reading| is_possible(reading.at()));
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
      let [first, second] = columns.map(value);
      let Some(at) = value(Some(time)).filter(|_| first.or(second).is_some()) else {
        continue;
      };
      // A time that no date has says nothing.
      let Some(at) = (at as i64 / 10).checked_mul(10_000) else {
        continue;
      };
      let point = points.entry(at).or_default();
      let reading = point.reading.with_at(at);
      let add = |sum: Option<f64>, kilobits: Option<f64>| match kilobits {
        Some(kilobits) => Some(sum.unwrap_or_default() + kilobits.abs() * 125.0),
        None => sum,
      };
      point.reading = match graph.name.as_str() {
        "cpu" => reading.with_cpu(first),
        "interface" => reading
          .with_download(add(reading.download(), first))
          .with_upload(add(reading.upload(), second)),
        "load" => reading.with_load(first),
        _ => reading,
      };
      match graph.name.as_str() {
        "arcsize" => point.arc = first.unwrap_or_default(),
        "memory" => point.available = first,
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

#[cfg(test)]
mod tests {
  use super::{
    super::stand_in::{Answer, OLDER, StandIn},
    *,
  };
  use crate::tls::Trust;

  mod load {
    use pretty_assertions::assert_eq;

    use super::*;

    /// Whether these are the times wanted. The clock is read a moment apart, and the time of a reading is cut to ten
    /// seconds.
    fn are_near(times: &[i64], wanted: &[i64]) -> bool {
      times.len() == wanted.len()
        && times
          .iter()
          .zip(wanted)
          .all(|(time, wanted)| (-5..=15).contains(&(time - wanted)))
    }

    /// Loads the history since so many seconds ago. The server puts one point at the start of each range that it is
    /// asked for. It returns the time of each reading and the ranges, all in seconds before now, and how many
    /// requests came.
    async fn load_since(latest: Option<i64>) -> (Vec<i64>, Vec<(i64, i64)>, usize) {
      let nas = StandIn::start(OLDER).await;
      nas.on("reporting.get_data", |asked| {
        let start = &asked[1]["start"];
        Answer::Result(json!([{"name":"cpu","legend":["time","cpu"],"data":[[start,25]]}]))
      });
      let url = format!("https://{}", nas.address).parse().unwrap();
      let mut client = Client::connect(&url, Trust::Any).await.unwrap();
      let now = mako_model::now();
      let latest = latest.map(|seconds| now - seconds * 1000);
      let readings = load(&mut client, latest, None).await.unwrap();
      let ago = |seconds: i64| now / 1000 - seconds;
      let script = nas.script();
      let ranges = script
        .received
        .iter()
        .filter(|(method, _)| method == "reporting.get_data")
        .map(|(_, asked)| {
          (
            ago(asked[1]["start"].as_i64().unwrap()),
            ago(asked[1]["end"].as_i64().unwrap()),
          )
        });
      let times = readings.iter().map(|reading| ago(reading.at() / 1000)).collect();
      (times, ranges.collect(), script.received.len())
    }

    #[tokio::test]
    async fn it_asks_for_90_days_in_two_ranges_that_meet() {
      let (times, ranges, _) = load_since(None).await;
      let [(start, middle), (next, end)] = ranges[..] else {
        panic!("{ranges:?}");
      };
      assert_eq!(middle, next);
      assert!(are_near(&[start, middle, end], &[90 * DAY, DAY, 0]), "{ranges:?}");
      assert!(are_near(&times, &[90 * DAY, DAY]), "{times:?}");
    }

    #[tokio::test]
    async fn it_asks_nothing_after_a_gap_of_under_a_minute() {
      assert_eq!(load_since(Some(10)).await, (Vec::new(), Vec::new(), 0));
    }

    /// A NAS knows the time only by its own clock, and Mako asks by its own. So one that is an hour ahead gives its newest
    /// hour late, and all that it gives counts.
    #[tokio::test]
    async fn it_drops_times_from_the_future_and_nothing_of_a_nas_whose_clock_is_ahead() {
      for lies in [false, true] {
        let nas = StandIn::start(OLDER).await;
        let now = mako_model::now() / 1000;
        nas.on("reporting.get_data", move |asked| {
          let time = |name: &str| asked[1][name].as_i64().unwrap();
          // It holds a reading for each minute until an hour from now.
          let mut times: Vec<_> = (now - 7200..=now + 3600)
            .step_by(60)
            .filter(|at| (time("start")..=time("end")).contains(at))
            .collect();
          if lies {
            times.extend([-60, now + 3600, now + 1000 * 365 * DAY]);
          }
          let rows: Vec<_> = times.iter().map(|at| json!([at, 25])).collect();
          Answer::Result(json!([{"name":"cpu","legend":["time","cpu"],"data":rows}]))
        });
        let url = format!("https://{}", nas.address).parse().unwrap();
        let mut client = Client::connect(&url, Trust::Any).await.unwrap();
        let readings = load(&mut client, Some((now - 1800) * 1000), None).await.unwrap();
        let times: Vec<_> = readings.iter().map(|reading| now - reading.at() / 1000).collect();
        let wanted: Vec<_> = (0..=30).rev().map(|minute| minute * 60).collect();
        assert!(are_near(&times, &wanted), "{times:?}");
      }
    }

    #[tokio::test]
    async fn it_starts_at_the_latest_reading() {
      let (times, ranges, _) = load_since(Some(3600)).await;
      let [(start, end)] = ranges[..] else {
        panic!("{ranges:?}");
      };
      assert!(are_near(&[start, end], &[3600, 0]), "{ranges:?}");
      assert!(are_near(&times, &[3600]), "{times:?}");
    }
  }
  mod merge {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_leaves_out_a_time_that_no_date_has() {
      let row = |at| vec![Some(at), Some(1.0)];
      let graph = Graph {
        data: vec![row(1e300), row(-1e300), row(f64::INFINITY), row(20.0)],
        legend: ["time", "cpu"].map(Into::into).into(),
        name: "cpu".into(),
      };
      let times: Vec<_> = merge(vec![graph], 0.0).iter().map(Reading::at).collect();
      assert_eq!(times, [20_000]);
    }

    #[test]
    fn it_reads_each_direction_of_the_network_by_itself() {
      let graph = |data| Graph {
        data,
        legend: ["time", "received", "sent"].map(Into::into).into(),
        name: "interface".into(),
      };
      let row = |at, received, sent| vec![Some(at), received, sent];
      let first = graph(vec![
        row(10.0, None, Some(8.0)),
        row(20.0, Some(8.0), None),
        row(30.0, None, None),
        row(40.0, Some(8.0), None),
      ]);
      let second = graph(vec![row(40.0, Some(16.0), Some(-24.0))]);
      let rates: Vec<_> = merge(vec![first, second], 0.0)
        .iter()
        .map(|reading| (reading.at(), reading.download(), reading.upload()))
        .collect();
      assert_eq!(
        rates,
        [
          (10_000, None, Some(1000.0)),
          (20_000, Some(1000.0), None),
          (40_000, Some(3000.0), Some(3000.0)),
        ]
      );
    }
  }
}
