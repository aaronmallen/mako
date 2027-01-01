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
  /// The ten seconds that the last reading belongs to.
  step: Option<Step>,
}

impl Averager {
  /// Ends the average at the end of a connection.
  pub fn flush(&mut self) -> Option<Reading> {
    self.last = None;
    self.step.take().map(|step| step.reading())
  }

  pub fn push(&mut self, reading: Reading) -> Option<Reading> {
    let done = self.step.take_if(|step| step.number != reading.step());
    let weight = self
      .last
      .replace(reading.at)
      .map_or(FIRST_MS, |last| (reading.at - last).clamp(1, STEP_MS));
    let step = self.step.get_or_insert_with(|| Step {
      number: reading.step(),
      ..Step::default()
    });
    step.add(weight as f64, &reading);
    done.map(|step| step.reading())
  }
}

/// The mean of values that each come with a weight. It keeps two numbers and no value, since a host whose clock stands
/// still never ends its step.
#[derive(Default)]
struct Mean {
  sum: f64,
  weight: f64,
}

impl Mean {
  fn add(&mut self, weight: f64, value: Option<f64>) {
    if let Some(value) = value {
      self.sum += weight * value;
      self.weight += weight;
    }
  }

  fn value(&self) -> Option<f64> {
    (self.weight > 0.0).then_some(self.sum / self.weight)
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
  /// What an agent sends of this to a Mako that it has not approved, which is all of it so far. It names every field, so
  /// that a new one does not build before somebody has sorted it here.
  #[must_use]
  pub const fn basics(self) -> Self {
    let Self {
      at,
      cpu,
      disk,
      download,
      gpu,
      latency,
      load,
      memory,
      upload,
    } = self;
    Self {
      at,
      cpu,
      disk,
      download,
      gpu,
      latency,
      load,
      memory,
      upload,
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

/// Ten seconds of readings.
#[derive(Default)]
struct Step {
  cpu: Mean,
  disk: Mean,
  download: Mean,
  gpu: Mean,
  latency: Mean,
  load: Mean,
  memory: Mean,
  number: i64,
  upload: Mean,
}

impl Step {
  fn add(&mut self, weight: f64, reading: &Reading) {
    self.cpu.add(weight, reading.cpu);
    self.disk.add(weight, reading.disk);
    self.download.add(weight, reading.download);
    self.gpu.add(weight, reading.gpu);
    self.latency.add(weight, reading.latency);
    self.load.add(weight, reading.load);
    self.memory.add(weight, reading.memory);
    self.upload.add(weight, reading.upload);
  }

  fn reading(&self) -> Reading {
    Reading {
      at: self.number * STEP_MS,
      cpu: self.cpu.value(),
      disk: self.disk.value(),
      download: self.download.value(),
      gpu: self.gpu.value(),
      latency: self.latency.value(),
      load: self.load.value(),
      memory: self.memory.value(),
      upload: self.upload.value(),
    }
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
      fn it_gives_one_average_for_a_clock_that_stands_still() {
        // One second for the first and a millisecond for each other one.
        let averages = averages((0..=3000).map(|number| (12_345, if number == 0 { 0.0 } else { 40.0 })));
        assert_eq!(averages, [(10_000, 30.0)]);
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

  mod step {
    use super::*;

    mod reading {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_averages_only_the_readings_that_hold_a_value() {
        let mut step = Step::default();
        step.add(1.0, &Reading::default().with_cpu(Some(10.0)).with_gpu(Some(40.0)));
        step.add(3.0, &Reading::default().with_cpu(Some(30.0)));
        step.add(2.0, &Reading::default());
        let mean = Reading::default().with_cpu(Some(25.0)).with_gpu(Some(40.0));
        assert_eq!(step.reading(), mean);
      }

      #[test]
      fn it_keeps_each_metric_in_its_own_place() {
        let reading = Reading::default()
          .with_at(20_000)
          .with_cpu(Some(1.0))
          .with_disk(Some(2.0))
          .with_download(Some(3.0))
          .with_gpu(Some(4.0))
          .with_latency(Some(5.0))
          .with_load(Some(6.0))
          .with_memory(Some(7.0))
          .with_upload(Some(8.0));
        let mut step = Step {
          number: reading.step(),
          ..Step::default()
        };
        step.add(1.0, &reading);
        assert_eq!(step.reading(), reading);
      }
    }
  }
}
