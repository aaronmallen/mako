use jiff::{Timestamp, ZonedDateTime, civil::Date, tz::TimeZone};
use mako_config::{Clock, NetworkUnits, Temperature, Units};
use mako_model::{Latency, Metric};

/// How long ago something was, in the largest unit that still tells two moments apart.
pub fn ago(milliseconds: i64) -> String {
  let seconds = (milliseconds.max(0) as f64 / 1000.0).round();
  let (count, unit) = match seconds {
    0.0 => return "now".to_owned(),
    ..120.0 => (seconds, "s"),
    ..7200.0 => (seconds / 60.0, "m"),
    ..172_800.0 => (seconds / 3600.0, "h"),
    _ => (seconds / 86_400.0, "d"),
  };
  format!("{count:.0}{unit} ago")
}

/// The top of a chart that has no natural limit, and its scale in four even steps.
pub fn ceiling(highest: f64, floor: f64) -> f64 {
  let step = highest.max(floor) / 4.0;
  let magnitude = 10_f64.powf(step.log10().floor());
  let nice = [1.0, 2.0, 2.5, 5.0, 10.0]
    .into_iter()
    .map(|factor| factor * magnitude)
    .find(|candidate| *candidate >= step * 0.999)
    .unwrap_or(step);
  nice * 4.0
}

pub fn clock(at: i64, clock: &Clock) -> String {
  local(at)
    .strftime(match clock {
      Clock::Custom(format) => format.as_str(),
      Clock::Twelve => "%-I:%M:%S %p",
      Clock::TwentyFour => "%H:%M:%S",
    })
    .to_string()
}

/// A number with a comma at each thousand.
pub fn count(number: usize) -> String {
  let digits = number.to_string();
  let mut text = String::new();
  for (index, digit) in digits.chars().enumerate() {
    if index > 0 && (digits.len() - index).is_multiple_of(3) {
      text.push(',');
    }
    text.push(digit);
  }
  text
}

pub fn day(at: i64) -> String {
  local(at).strftime("%b %-d").to_string()
}

pub fn latency_ceiling(highest: f64) -> f64 {
  [4., 8., 20., 40., 80., 200., 400., 800., 2000., 4000., 8000.]
    .into_iter()
    .find(|top| highest <= *top)
    .unwrap_or(12_000.)
}

pub fn latency_reason(latency: Latency) -> Option<&'static str> {
  Some(match latency {
    Latency::Busy => "Too busy to time",
    Latency::Local => "This is the computer Mako runs on",
    Latency::Milliseconds(_) => return None,
    Latency::NoAnswer => "No answer to the last ping",
    Latency::Pending => "Not measured yet",
  })
}

/// The top of a load graph, with 5% of room over the highest value.
pub fn load_ceiling(highest: f64) -> f64 {
  let mut top = 0.5;
  while top < highest * 1.05 {
    top *= 2.0;
  }
  top
}

/// The day of a time, on this computer.
pub fn local_day(at: i64) -> Date {
  local(at).date()
}

/// A label of an axis. It has as many digits as its value needs.
pub fn mark(metric: Metric, value: f64, units: NetworkUnits) -> String {
  match metric {
    Metric::Cpu | Metric::Disk | Metric::Gpu | Metric::Memory => format!("{value}%"),
    Metric::Latency | Metric::Load | Metric::Network if value == 0.0 => "0".into(),
    Metric::Latency if value.fract() == 0.0 => format!("{} ms", count(value as usize)),
    Metric::Latency => format!("{value} ms"),
    Metric::Load => value.to_string(),
    Metric::Network => {
      let (names, value) = traffic_units(value, units);
      let (value, unit) = scale(value, 1000.0, 1);
      let is_short = (value * 10.0 - (value * 10.0).round()).abs() < 1e-6;
      let digits = if unit > 1 { 2 - usize::from(is_short) } else { 0 };
      format!("{value:.digits$} {}/s", names[unit])
    }
  }
}

pub fn milliseconds(value: f64) -> String {
  if value < 0.05 {
    "<0.1 ms".into()
  } else if value < 9.95 {
    format!("{value:.1} ms")
  } else {
    format!("{} ms", count(value.round() as usize))
  }
}

/// A time today, or the day for anything older.
pub fn moment(at: i64, now: i64, clock: &Clock) -> String {
  if local(at).date() == local(now).date() {
    time(at, clock)
  } else {
    format!("{} {}", day(at), time(at, clock))
  }
}

/// A day in the past, with the year when that is another one.
pub fn on_day(at: i64, now: i64, clock: &Clock) -> String {
  let (day, today) = (local(at), local(now));
  let time = time(at, clock);
  if day.date() == today.date() {
    format!("today at {time}")
  } else if day.year() == today.year() {
    format!("on {} at {time}", day.strftime("%-d %b"))
  } else {
    format!("on {} at {time}", day.strftime("%-d %b %Y"))
  }
}

pub fn percent(value: f64) -> String {
  format!("{value:.0}%")
}

pub fn rate(bytes: f64) -> String {
  traffic(bytes, NetworkUnits::Bytes)
}

/// Reads a day that a person typed. Without a year it is one of this year.
pub fn read_day(text: &str, today: Date) -> Option<Date> {
  let text = text.trim().replace(',', "");
  let with_year = format!("{text} {}", today.year());
  let styles = ["%Y-%m-%d", "%d %b %Y", "%b %d %Y"];
  let read = |text: &str| styles.iter().find_map(|style| Date::strptime(style, text).ok());
  // A year of two digits would be one of long ago.
  read(&text)
    .or_else(|| read(&with_year))
    .filter(|day| day.year() >= 1000)
}

/// The words of a program or a host as a sentence that others can follow.
pub fn sentence(text: &str) -> String {
  let text = text.trim();
  if text.ends_with(['.', '!', '?']) {
    text.to_owned()
  } else {
    format!("{text}.")
  }
}

/// A network rate without its unit, for a table with no room for one.
pub fn short_traffic(bytes: f64, units: NetworkUnits) -> String {
  let (value, unit) = scale(bytes * per_byte(units), 1000.0, 1);
  let digits = usize::from(unit > 1);
  format!("{value:.digits$}{}", ["B", "K", "M", "G", "T"][unit])
}

/// Since when something is so, as it stands behind a sentence.
pub fn since(at: i64, now: i64, clock: &Clock) -> String {
  let (day, today) = (local(at).date(), local(now).date());
  let time = time(at, clock);
  if day == today {
    format!("since {time}")
  } else if day.tomorrow().ok() == Some(today) {
    format!("since yesterday at {time}")
  } else {
    let format = if day.year() == today.year() {
      "%-d %B"
    } else {
      "%-d %B %Y"
    };
    format!("since {}, {time}", day.strftime(format))
  }
}

pub fn size(bytes: f64, units: Units) -> String {
  let (base, names) = match units {
    Units::Binary => (1024.0, ["B", "KiB", "MiB", "GiB", "TiB", "PiB"]),
    Units::Decimal => (1000.0, ["B", "KB", "MB", "GB", "TB", "PB"]),
  };
  let (value, unit) = scale(bytes, base, 0);
  let digits = usize::from(unit > 2);
  format!("{value:.digits$} {}", names[unit])
}

pub fn temperature(celsius: f64, unit: Temperature) -> String {
  let sign = match unit {
    Temperature::Celsius => "°C",
    Temperature::Fahrenheit => "°F",
    Temperature::Kelvin => " K",
    Temperature::Rankine => "°R",
  };
  // `{:.0}` alone would make 84 of 84.5.
  format!("{:.0}{sign}", unit.from_celsius(celsius).round())
}

pub fn time(at: i64, clock: &Clock) -> String {
  local(at)
    .strftime(match clock {
      Clock::Custom(format) => format.as_str(),
      Clock::Twelve => "%-I:%M %p",
      Clock::TwentyFour => "%H:%M",
    })
    .to_string()
}

/// A network rate, in the units the user chose.
pub fn traffic(bytes: f64, units: NetworkUnits) -> String {
  let (names, value) = traffic_units(bytes, units);
  let (value, unit) = scale(value, 1000.0, 1);
  let digits = usize::from(unit > 1);
  format!("{value:.digits$} {}/s", names[unit])
}

/// The top of a network chart, in bytes, that reads well in the units the user chose.
pub fn traffic_ceiling(highest: f64, floor: f64, units: NetworkUnits) -> f64 {
  ceiling(highest * per_byte(units), floor) / per_byte(units)
}

pub fn uptime(seconds: u64) -> String {
  let (days, hours, minutes) = (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60);
  if days > 0 {
    format!("up {days}d {hours}h")
  } else if hours > 0 {
    format!("up {hours}h {minutes}m")
  } else {
    format!("up {minutes}m")
  }
}

pub fn value(metric: Metric, value: f64, units: NetworkUnits) -> String {
  match metric {
    Metric::Cpu | Metric::Disk | Metric::Gpu | Metric::Memory => percent(value),
    Metric::Latency => milliseconds(value),
    Metric::Load => format!("{value:.2}"),
    Metric::Network => traffic(value, units),
  }
}

pub fn weekday(at: i64) -> String {
  local(at).strftime("%a").to_string()
}

/// A day with its year, as in 27 Dec 2026.
pub fn whole_day(at: i64) -> String {
  local(at).strftime("%-d %b %Y").to_string()
}

/// A time as the clock of this computer shows it. A host can send any number, and one that no date fits is the start of
/// 1970.
fn local(at: i64) -> ZonedDateTime {
  let at = Timestamp::from_millisecond(at).unwrap_or_default();
  at.to_zoned_datetime(TimeZone::system())
}

const fn per_byte(units: NetworkUnits) -> f64 {
  match units {
    NetworkUnits::Bits => 8.0,
    NetworkUnits::Bytes => 1.0,
  }
}

/// Divides a number until it is below its base, starting no lower than the given unit.
fn scale(value: f64, base: f64, lowest: usize) -> (f64, usize) {
  let mut unit = lowest;
  let mut scaled = value / base.powi(lowest as i32);
  while scaled >= base * 0.9995 && unit < 4 {
    scaled /= base;
    unit += 1;
  }
  (scaled, unit)
}

const fn traffic_units(bytes: f64, units: NetworkUnits) -> ([&'static str; 5], f64) {
  let names = match units {
    NetworkUnits::Bits => ["bit", "kbit", "Mbit", "Gbit", "Tbit"],
    NetworkUnits::Bytes => ["B", "KB", "MB", "GB", "TB"],
  };
  (names, bytes * per_byte(units))
}

#[cfg(test)]
mod tests {
  use super::*;

  mod ago {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_moves_to_a_larger_unit_at_two_of_it() {
      let words = [-5, 0, 1, 76, 119, 120, 300, 7199, 7200, 10_800, 172_799, 172_800]
        .map(|seconds| ago(seconds * 1000))
        .join(", ");
      assert_eq!(
        words,
        "now, now, 1s ago, 76s ago, 119s ago, 2m ago, 5m ago, 120m ago, 2h ago, 3h ago, 48h ago, 2d ago"
      );
    }
  }

  mod ceiling {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_rounds_up_to_four_readable_steps() {
      assert_eq!(ceiling(7.1, 1.0), 8.0);
      assert_eq!(ceiling(0.0, 1.0), 1.0);
      assert_eq!(ceiling(93e6, 1e6), 100e6);
      assert_eq!(ceiling(100e6, 1e6), 100e6);
    }
  }

  mod latency_ceiling {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_fits_the_highest_visible_latency() {
      for (highest, top) in [
        (0.4, 4.),
        (3., 4.),
        (18., 20.),
        (240., 400.),
        (4800., 8000.),
        (9999., 12000.),
      ] {
        assert_eq!(latency_ceiling(highest), top);
      }
      assert_eq!(mark(Metric::Latency, 0., NetworkUnits::Bits), "0");
      assert_eq!(mark(Metric::Latency, 2000., NetworkUnits::Bits), "2,000 ms");
    }
  }

  mod load_ceiling {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_doubles_until_there_is_room_over_the_highest_load() {
      for (highest, top) in [
        (0.0, 0.5),
        (0.47, 0.5),
        (0.48, 1.0),
        (1.0, 2.0),
        (3.8, 4.0),
        (3.9, 8.0),
        (300.0, 512.0),
      ] {
        assert_eq!(load_ceiling(highest), top, "{highest}");
      }
    }
  }

  mod local {
    use std::process::Command;

    use pretty_assertions::assert_eq;

    use super::*;

    /// The day and the time that the system itself gives for this second.
    fn of_system(second: i64) -> String {
      let output = if cfg!(windows) {
        let time =
          format!("[DateTimeOffset]::FromUnixTimeSeconds({second}).ToLocalTime().ToString('yyyy-MM-dd HH:mm')");
        Command::new("powershell")
          .args(["-NoProfile", "-Command", &time])
          .output()
      } else {
        let time = if cfg!(target_os = "macos") {
          ["-r".into(), second.to_string()]
        } else {
          ["-d".into(), format!("@{second}")]
        };
        Command::new("/bin/date").args(time).arg("+%Y-%m-%d %H:%M").output()
      };
      String::from_utf8(output.unwrap().stdout).unwrap().trim().into()
    }

    #[test]
    fn it_shows_the_start_of_1970_for_a_time_that_no_date_fits() {
      for at in [i64::MIN, 253_402_300_800_000, i64::MAX] {
        assert_eq!(local(at), local(0));
      }
    }

    #[test]
    fn it_shows_the_time_that_the_system_shows() {
      // A day in winter and one in summer.
      for second in [1_768_478_400, 1_784_116_800] {
        assert_eq!(
          format!(
            "{} {}",
            local_day(second * 1000),
            time(second * 1000, &Clock::TwentyFour)
          ),
          of_system(second)
        );
      }
    }
  }

  mod mark {
    use mako_config::NetworkUnits::{Bits, Bytes};
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_keeps_the_digits_of_a_grid_with_eight_parts() {
      assert_eq!(mark(Metric::Cpu, 87.5, Bytes), "87.5%");
      assert_eq!(mark(Metric::Cpu, 0.0, Bytes), "0%");
      assert_eq!(mark(Metric::Load, 0.125, Bytes), "0.125");
      assert_eq!(mark(Metric::Network, 0.0, Bytes), "0");
      assert_eq!(mark(Metric::Network, 1.25e6, Bytes), "1.25 MB/s");
      assert_eq!(mark(Metric::Network, 2.5e6, Bytes), "2.5 MB/s");
      assert_eq!(mark(Metric::Network, 125e6, Bits), "1.0 Gbit/s");
    }
  }

  mod milliseconds {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_keeps_small_and_large_delays_in_milliseconds() {
      for (ms, text) in [
        (0.04, "<0.1 ms"),
        (0.05, "0.1 ms"),
        (0.4, "0.4 ms"),
        (9.8, "9.8 ms"),
        (10., "10 ms"),
        (24., "24 ms"),
        (2100., "2,100 ms"),
      ] {
        assert_eq!(milliseconds(ms), text);
      }
    }
  }

  mod rate {
    use mako_config::NetworkUnits::{Bits, Bytes};
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_never_shows_a_thousand_of_a_smaller_unit() {
      assert_eq!(rate(0.0), "0 KB/s");
      assert_eq!(rate(999_900.0), "1.0 MB/s");
      assert_eq!(short_traffic(34_200_000.0, Bytes), "34.2M");
      assert_eq!(short_traffic(240_000.0, Bytes), "240K");
      assert_eq!(traffic(125e6, Bits), "1.0 Gbit/s");
      assert_eq!(short_traffic(1e6, Bits), "8.0M");
    }
  }

  mod since {
    use jiff::civil::date;
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_names_the_day_only_when_it_is_another_one() {
      let at = |month, day, hour| {
        let time = date(2026, month, day).at(hour, 5, 0, 0);
        let time = time.to_zoned_datetime(TimeZone::system()).unwrap();
        time.timestamp().as_millisecond()
      };
      let since = |then| since(then, at(12, 27, 23), &Clock::TwentyFour);
      assert_eq!(since(at(12, 27, 0)), "since 00:05");
      assert_eq!(since(at(12, 26, 23)), "since yesterday at 23:05");
      assert_eq!(since(at(12, 24, 8)), "since 24 December, 08:05");
      assert_eq!(
        super::since(at(12, 24, 8), at(12, 27, 8) + 366 * 86_400_000, &Clock::Twelve),
        "since 24 December 2026, 8:05 AM"
      );
    }
  }

  mod size {
    use mako_config::Units;
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_follows_the_chosen_units() {
      let bytes = 64.0 * 1024.0 * 1024.0 * 1024.0;
      assert_eq!(size(bytes, Units::Binary), "64.0 GiB");
      assert_eq!(size(bytes, Units::Decimal), "68.7 GB");
      assert_eq!(size(0.0, Units::Binary), "0 B");
    }
  }

  mod temperature {
    use mako_config::Temperature;
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_converts_from_celsius() {
      assert_eq!(temperature(61.0, Temperature::Fahrenheit), "142°F");
      assert_eq!(temperature(61.0, Temperature::Kelvin), "334 K");
    }

    #[test]
    fn it_rounds_a_half_up() {
      let shown = [84.4, 84.5, 85.0].map(|celsius| temperature(celsius, Temperature::Celsius));
      assert_eq!(shown, ["84°C", "85°C", "85°C"]);
    }
  }

  mod uptime {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_shows_the_two_largest_parts() {
      assert_eq!(uptime(41 * 86_400 + 6 * 3600 + 59), "up 41d 6h");
      assert_eq!(uptime(59), "up 0m");
    }
  }
}
