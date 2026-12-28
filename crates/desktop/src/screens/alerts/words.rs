//! The words for a kind of trouble, a value and a limit. The open alerts and the rules share them.

use mako_config::Temperature;
use mako_model::{DownReason, RuleMetric, Sensor, Trouble};

/// What is wrong, as one or two sentences that do not name the host, except for a host that is down.
pub fn trouble(host: &str, trouble: &Trouble, unit: Temperature) -> String {
  match trouble {
    Trouble::AgentUpdate {
      current,
      newest,
    } => format!("Agent update: {current} → {newest}."),
    Trouble::AppCrashed {
      app,
    } => format!("App {app} crashed."),
    Trouble::AppNeedsAction {
      app,
    } => format!("App {app} needs action."),
    Trouble::AppUpdate {
      app,
      current,
      newest,
    } => match (current, newest) {
      (Some(current), Some(newest)) => format!("App update for {app}: {current} → {newest}."),
      (None, Some(newest)) => format!("App update for {app}: {newest}."),
      (_, None) => format!("App update for {app}. TrueNAS gives no versions."),
    },
    Trouble::DiskFull {
      disk,
      limit,
      value,
    } => {
      let limit = percent(*limit);
      match value {
        Some(value) => format!("Disk {disk} is {} full. The limit is {limit}.", percent(*value)),
        None => format!("Disk {disk} is over its limit of {limit}. No reading now."),
      }
    }
    Trouble::HostDown {
      reason,
    } => format!("{host} is down: {}.", down(*reason)),
    Trouble::Metric {
      limit,
      metric,
      value,
      ..
    } => over(
      self::metric(*metric),
      &amount(*metric, *limit),
      value.map(|value| amount(*metric, value)),
    ),
    Trouble::Temperature {
      limit,
      sensor,
      value,
      ..
    } => {
      let name = match sensor {
        Sensor::Cpu => "CPU",
        Sensor::Gpu => "GPU",
      };
      let limit = temperature(*limit, unit);
      let value = value.map(|value| {
        let shown = temperature(value, unit);
        // Rounded, a value just over its limit would look like the limit itself.
        if shown == limit {
          with_unit(decimal(unit.from_celsius(value)), unit)
        } else {
          shown
        }
      });
      over(name, &limit, value)
    }
  }
}

/// A value or a limit of a metric, with its unit. Network is always in Mbit/s here.
pub fn amount(metric: RuleMetric, value: f64) -> String {
  match metric {
    RuleMetric::Cpu | RuleMetric::Gpu | RuleMetric::Memory => percent(value),
    RuleMetric::Download | RuleMetric::Upload => format!("{} Mbit/s", decimal(value)),
    RuleMetric::Load => decimal(value).to_string(),
  }
}

pub const fn kind(trouble: &Trouble) -> &'static str {
  match trouble {
    Trouble::AgentUpdate {
      ..
    } => "Agent update",
    Trouble::AppCrashed {
      ..
    } => "App crashed",
    Trouble::AppNeedsAction {
      ..
    } => "App needs action",
    Trouble::AppUpdate {
      ..
    } => "App update",
    Trouble::DiskFull {
      ..
    } => "Disk nearly full",
    Trouble::HostDown {
      ..
    } => "Host down",
    Trouble::Metric {
      metric, ..
    } => self::metric(*metric),
    Trouble::Temperature {
      sensor, ..
    } => match sensor {
      Sensor::Cpu => "CPU temperature",
      Sensor::Gpu => "GPU temperature",
    },
  }
}

pub const fn metric(metric: RuleMetric) -> &'static str {
  match metric {
    RuleMetric::Cpu => "CPU",
    RuleMetric::Download => "Download",
    RuleMetric::Gpu => "GPU",
    RuleMetric::Load => "Load",
    RuleMetric::Memory => "Memory",
    RuleMetric::Upload => "Upload",
  }
}

pub fn percent(value: f64) -> String {
  format!("{}%", decimal(value))
}

/// A temperature in the unit from Options, as a whole number.
pub fn temperature(celsius: f64, unit: Temperature) -> String {
  with_unit(unit.from_celsius(celsius).round(), unit)
}

/// One decimal at most, and none when it is zero.
fn decimal(value: f64) -> f64 {
  (value * 10.0).round() / 10.0 + 0.0
}

const fn down(reason: DownReason) -> &'static str {
  match reason {
    DownReason::AgentTooOld => "agent too old",
    DownReason::CannotRead => "cannot read the host",
    DownReason::CertificateChanged => "certificate changed",
    DownReason::LoginRefused => "login refused",
    DownReason::NoAnswer => "no answer",
  }
}

fn over(name: &str, limit: &str, value: Option<String>) -> String {
  match value {
    Some(value) => format!("{name} at {value}. The limit is {limit}."),
    None => format!("{name} over its limit of {limit}. No reading now."),
  }
}

fn with_unit(value: f64, unit: Temperature) -> String {
  let sign = match unit {
    Temperature::Celsius => "°C",
    Temperature::Fahrenheit => "°F",
    Temperature::Kelvin => "K",
    Temperature::Rankine => "°R",
  };
  format!("{value} {sign}")
}

#[cfg(test)]
mod tests {
  use super::*;

  mod trouble {
    use pretty_assertions::assert_eq;

    use super::*;

    fn heat(value: Option<f64>) -> Trouble {
      Trouble::Temperature {
        limit: 85.0,
        minutes: 5,
        sensor: Sensor::Cpu,
        value,
      }
    }

    fn say(trouble: &Trouble) -> String {
      let words = super::super::trouble("pi", trouble, Temperature::Celsius);
      format!("{}: {words}", kind(trouble))
    }

    #[test]
    fn it_has_words_for_each_of_the_14_kinds() {
      let metric = |metric, value, limit| {
        say(&Trouble::Metric {
          limit,
          metric,
          minutes: 5,
          value: Some(value),
        })
      };
      let down = |reason| {
        say(&Trouble::HostDown {
          reason,
        })
      };
      let said = [
        down(DownReason::NoAnswer),
        metric(RuleMetric::Cpu, 97.04, 90.0),
        metric(RuleMetric::Gpu, 99.0, 95.0),
        metric(RuleMetric::Memory, 94.0, 90.0),
        metric(RuleMetric::Load, 71.24, 64.0),
        metric(RuleMetric::Download, 1940.0, 800.0),
        metric(RuleMetric::Upload, 512.0, 400.0),
        say(&Trouble::DiskFull {
          disk: "/srv".into(),
          limit: 90.0,
          value: Some(90.4),
        }),
        say(&heat(Some(91.3))),
        say(&Trouble::Temperature {
          limit: 84.0,
          minutes: 5,
          sensor: Sensor::Gpu,
          value: Some(84.3),
        }),
        say(&Trouble::AppCrashed {
          app: "jellyfin".into(),
        }),
        say(&Trouble::AppNeedsAction {
          app: "photos".into(),
        }),
        say(&Trouble::AgentUpdate {
          current: "26.12.2".into(),
          newest: "27.1.0".into(),
        }),
        say(&Trouble::AppUpdate {
          app: "plex".into(),
          current: Some("1.41.2".into()),
          newest: Some("1.41.3".into()),
        }),
      ];
      assert_eq!(
        said,
        [
          "Host down: pi is down: no answer.",
          "CPU: CPU at 97%. The limit is 90%.",
          "GPU: GPU at 99%. The limit is 95%.",
          "Memory: Memory at 94%. The limit is 90%.",
          "Load: Load at 71.2. The limit is 64.",
          "Download: Download at 1940 Mbit/s. The limit is 800 Mbit/s.",
          "Upload: Upload at 512 Mbit/s. The limit is 400 Mbit/s.",
          "Disk nearly full: Disk /srv is 90.4% full. The limit is 90%.",
          "CPU temperature: CPU at 91 °C. The limit is 85 °C.",
          "GPU temperature: GPU at 84.3 °C. The limit is 84 °C.",
          "App crashed: App jellyfin crashed.",
          "App needs action: App photos needs action.",
          "Agent update: Agent update: 26.12.2 → 27.1.0.",
          "App update: App update for plex: 1.41.2 → 1.41.3.",
        ]
      );
      let others = [
        DownReason::AgentTooOld,
        DownReason::CannotRead,
        DownReason::CertificateChanged,
        DownReason::LoginRefused,
      ];
      assert_eq!(
        others.map(down),
        [
          "Host down: pi is down: agent too old.",
          "Host down: pi is down: cannot read the host.",
          "Host down: pi is down: certificate changed.",
          "Host down: pi is down: login refused.",
        ]
      );
    }

    #[test]
    fn it_has_words_for_a_value_or_a_version_that_is_not_there() {
      let update = |newest: Option<&str>| {
        say(&Trouble::AppUpdate {
          app: "frigate".into(),
          current: None,
          newest: newest.map(Into::into),
        })
      };
      assert_eq!(
        update(None),
        "App update: App update for frigate. TrueNAS gives no versions."
      );
      assert_eq!(update(Some("2.0")), "App update: App update for frigate: 2.0.");
      assert_eq!(
        say(&heat(None)),
        "CPU temperature: CPU over its limit of 85 °C. No reading now."
      );
      let disk = Trouble::DiskFull {
        disk: "tank".into(),
        limit: 90.0,
        value: None,
      };
      assert_eq!(
        say(&disk),
        "Disk nearly full: Disk tank is over its limit of 90%. No reading now."
      );
    }

    #[test]
    fn it_takes_each_unit_of_temperature() {
      let units = [
        Temperature::Celsius,
        Temperature::Fahrenheit,
        Temperature::Kelvin,
        Temperature::Rankine,
      ];
      assert_eq!(
        units.map(|unit| super::super::trouble("pi", &heat(Some(91.0)), unit)),
        [
          "CPU at 91 °C. The limit is 85 °C.",
          "CPU at 196 °F. The limit is 185 °F.",
          "CPU at 364 K. The limit is 358 K.",
          "CPU at 655 °R. The limit is 645 °R.",
        ]
      );
    }
  }
}
