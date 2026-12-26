use getset::{CopyGetters, WithSetters};
use serde::{Deserialize, Serialize};

use crate::Metric;

const STEP_MS: i64 = 10_000;

/// Turns readings of any pace into one average per ten seconds.
#[derive(Default)]
pub struct Averager(Vec<Reading>);

impl Averager {
  pub fn flush(&mut self) -> Option<Reading> {
    let at = self.0.first()?.step() * STEP_MS;
    Some(Reading::mean(at, &std::mem::take(&mut self.0)))
  }

  pub fn push(&mut self, reading: Reading) -> Option<Reading> {
    let done = self
      .0
      .first()
      .is_some_and(|first| first.step() != reading.step())
      .then(|| self.flush())
      .flatten();
    self.0.push(reading);
    done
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
  load: Option<f64>,
  memory: Option<f64>,
  upload: Option<f64>,
}

impl Reading {
  pub fn mean(at: i64, readings: &[Self]) -> Self {
    let mean = |value: fn(&Self) -> Option<f64>| {
      let values: Vec<f64> = readings.iter().filter_map(value).collect();
      (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
    };
    Self {
      at,
      cpu: mean(Self::cpu),
      disk: mean(Self::disk),
      download: mean(Self::download),
      gpu: mean(Self::gpu),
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

  mod reading {
    use super::*;

    mod mean {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_averages_only_the_readings_that_hold_a_value() {
        let readings = [
          Reading::default().with_cpu(Some(10.0)).with_gpu(Some(40.0)),
          Reading::default().with_cpu(Some(30.0)),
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
