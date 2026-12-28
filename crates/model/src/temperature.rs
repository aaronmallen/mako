use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

/// The unit that temperatures show in. Readings and limits are always kept in °C.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Temperature {
  #[default]
  Celsius,
  Fahrenheit,
  Kelvin,
  Rankine,
}

impl Temperature {
  pub fn from_celsius(self, celsius: f64) -> f64 {
    match self {
      Self::Celsius => celsius,
      Self::Fahrenheit => celsius * 1.8 + 32.0,
      Self::Kelvin => celsius + 273.15,
      Self::Rankine => (celsius + 273.15) * 1.8,
    }
  }

  /// A limit in °C as a whole number in this unit.
  pub fn limit(self, celsius: f64) -> u16 {
    self.from_celsius(celsius).round() as u16
  }

  /// A limit that somebody typed in this unit, in °C. Three decimals bring the same number back in this unit, and are
  /// few enough to go through JSON unchanged.
  pub fn limit_to_celsius(self, limit: u16) -> f64 {
    let limit = f64::from(limit);
    let celsius = match self {
      Self::Celsius => limit,
      Self::Fahrenheit => (limit - 32.0) / 1.8,
      Self::Kelvin => limit - 273.15,
      Self::Rankine => limit / 1.8 - 273.15,
    };
    (celsius * 1000.0).round() / 1000.0
  }

  /// The lowest and the highest limit in this unit. Both are between 1 and 150 °C.
  pub const fn limits(self) -> RangeInclusive<u16> {
    match self {
      Self::Celsius => 1..=150,
      Self::Fahrenheit => 34..=302,
      Self::Kelvin => 275..=423,
      Self::Rankine => 494..=761,
    }
  }

  /// The limit that a new rule starts with, which is 85 °C.
  pub fn starting_limit(self) -> u16 {
    self.limit(85.0)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod temperature {
    use super::*;

    const ALL: [Temperature; 4] = [
      Temperature::Celsius,
      Temperature::Fahrenheit,
      Temperature::Kelvin,
      Temperature::Rankine,
    ];

    mod limit {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_gives_back_each_number_that_a_user_can_type() {
        for unit in ALL {
          for typed in unit.limits() {
            let kept = unit.limit_to_celsius(typed);
            assert!((1.0..=150.0).contains(&kept), "{typed} {unit:?} is {kept} °C");
            assert_eq!(unit.limit(kept), typed, "{unit:?}");
            let sent = serde_json::to_string(&kept).unwrap();
            assert_eq!(serde_json::from_str::<f64>(&sent).unwrap(), kept, "{unit:?}");
          }
        }
      }
    }

    mod limits {
      use super::*;

      #[test]
      fn it_holds_every_whole_number_of_the_range() {
        for unit in ALL {
          let (lowest, highest) = (*unit.limits().start(), *unit.limits().end());
          assert!(unit.from_celsius(1.0) > f64::from(lowest - 1), "{unit:?}");
          assert!(unit.from_celsius(150.0) < f64::from(highest + 1), "{unit:?}");
        }
      }
    }

    mod starting_limit {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_is_85_degrees_in_each_unit() {
        assert_eq!(ALL.map(Temperature::starting_limit), [85, 185, 358, 645]);
      }
    }
  }
}
