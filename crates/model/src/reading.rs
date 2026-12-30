use getset::{CopyGetters, WithSetters};
use serde::{Deserialize, Serialize};

use crate::Metric;

/// What the first reading of a connection counts for.
const FIRST_MS: i64 = 1000;
const STEP_MS: i64 = 10_000;

/// Turns readings of any pace into one average per ten seconds. Each counts for the time since the one before it, so
/// that a pace that changes in the middle does not bend the average.
#[derive(Default)]
pub struct Averager {
  /// When the last reading was, or nothing at the start of a connection.
  last: Option<i64>,
  /// Each with its weight.
  readings: Vec<(f64, Reading)>,
}

impl Averager {
  /// Ends the average at the end of a connection.
  pub fn flush(&mut self) -> Option<Reading> {
    self.last = None;
    self.finish()
  }

  pub fn push(&mut self, reading: Reading) -> Option<Reading> {
    let is_next = |(_, first): &(f64, Reading)| first.step() != reading.step();
    let done = self
      .readings
      .first()
      .is_some_and(is_next)
      .then(|| self.finish())
      .flatten();
    let weight = self
      .last
      .replace(reading.at)
      .map_or(FIRST_MS, |last| (reading.at - last).clamp(1, STEP_MS));
    self.readings.push((weight as f64, reading));
    done
  }

  fn finish(&mut self) -> Option<Reading> {
    let at = self.readings.first()?.1.step() * STEP_MS;
    Some(Reading::mean(at, &std::mem::take(&mut self.readings)))
  }
}

#[derive(Clone, Copy, CopyGetters, Debug, Default, Deserialize, PartialEq, Serialize, WithSetters)]
#[getset(get_copy = "pub", set_with = "pub")]
pub struct Reading {
  at: i64,
  cpu: Option<f64>,
  disk: Option<f64>,
  download: Option<f64>,
  gpu: Option<f64>,
  #[serde(skip)]
  latency: Option<f64>,
  load: Option<f64>,
  memory: Option<f64>,
  upload: Option<f64>,
}

impl Reading {
  /// The mean of readings that each come with a weight.
  fn mean(at: i64, readings: &[(f64, Self)]) -> Self {
    let mean = |value: fn(&Self) -> Option<f64>| {
      let values = || {
        readings
          .iter()
          .filter_map(|(weight, reading)| Some((weight, value(reading)?)))
      };
      let total: f64 = values().map(|(weight, _)| weight).sum();
      (total > 0.0).then(|| values().map(|(weight, value)| weight * value).sum::<f64>() / total)
    };
    Self {
      at,
      cpu: mean(Self::cpu),
      disk: mean(Self::disk),
      download: mean(Self::download),
      gpu: mean(Self::gpu),
      latency: mean(Self::latency),
      load: mean(Self::load),
      memory: mean(Self::memory),
      upload: mean(Self::upload),
    }
  }

  pub fn value(&self, metric: Metric) -> Option<f64> {
    match metric {
      Metric::Cpu => self.cpu,
      Metric::Disk => self.disk,
      Metric::Gpu => self.gpu,
      Metric::Latency => self.latency,
      Metric::Load => self.load,
      Metric::Memory => self.memory,
      Metric::Network => self.download,
    }
  }

  const fn step(&self) -> i64 {
    self.at.div_euclid(STEP_MS)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod averager {
    use super::*;

    mod push {
      use pretty_assertions::assert_eq;

      use super::*;

      /// The averages of readings at these times in milliseconds with this CPU.
      fn averages(readings: impl IntoIterator<Item = (i64, f64)>) -> Vec<(i64, f64)> {
        let mut averager = Averager::default();
        let mut done: Vec<Reading> = readings
          .into_iter()
          .filter_map(|(at, cpu)| averager.push(Reading::default().with_at(at).with_cpu(Some(cpu))))
          .collect();
        done.extend(averager.flush());
        done.iter().map(|step| (step.at(), step.cpu().unwrap())).collect()
      }

      #[test]
      fn it_counts_a_reading_after_a_gap_for_ten_seconds_at_most() {
        let averages = averages([(0, 0.0), (100_000, 100.0), (105_000, 0.0)]);
        assert_eq!(averages[0], (0, 0.0));
        assert_eq!(averages[1].0, 100_000);
        assert!((averages[1].1 - 100.0 * 10.0 / 15.0).abs() < 1e-9);
      }

      #[test]
      fn it_counts_the_first_reading_of_a_connection_for_a_second() {
        let mut averager = Averager::default();
        let reading = |at: i64, cpu: f64| Reading::default().with_at(at).with_cpu(Some(cpu));
        averager.push(reading(0, 0.0));
        averager.flush();
        averager.push(reading(9000, 100.0));
        averager.push(reading(9500, 0.0));
        assert!((averager.flush().unwrap().cpu().unwrap() - 100.0 / 1.5).abs() < 1e-9);
      }

      #[test]
      fn it_gives_one_average_for_ten_seconds_at_any_pace() {
        for pace in [100, 1000, 2000, 5000] {
          let averages = averages((0..60_000 / pace).map(|step| (step * pace, 40.0)));
          assert_eq!(averages.len(), 6, "{pace}");
          assert!(averages.iter().all(|(_, cpu)| (cpu - 40.0).abs() < 1e-9));
        }
      }

      #[test]
      fn it_weighs_each_reading_by_its_time() {
        let slow = (0..5).map(|second| (second * 1000, 100.0));
        let fast = (1..=50).map(|step| (4000 + step * 100, 0.0));
        let averages = averages(slow.chain(fast));
        assert_eq!(averages.len(), 1);
        assert!((averages[0].1 - 50.0).abs() < 1e-9, "{averages:?}");
      }
    }
  }

  mod reading {
    use super::*;

    mod mean {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_averages_only_the_latency_that_was_measured() {
        let readings = [
          (1.0, Reading::default().with_latency(Some(10.0))),
          (3.0, Reading::default().with_latency(Some(30.0))),
          (2.0, Reading::default()),
        ];
        assert_eq!(Reading::mean(0, &readings).latency(), Some(25.0));
      }

      #[test]
      fn it_averages_only_the_readings_that_hold_a_value() {
        let readings = [
          (1.0, Reading::default().with_cpu(Some(10.0)).with_gpu(Some(40.0))),
          (1.0, Reading::default().with_cpu(Some(30.0))),
        ];
        let mean = Reading::mean(5, &readings);
        assert_eq!(
          mean,
          Reading::default().with_at(5).with_cpu(Some(20.0)).with_gpu(Some(40.0))
        );
      }
    }
  }
}
