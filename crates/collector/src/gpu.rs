use mako_model::Gpu;

#[cfg(windows)]
pub const NVIDIA_QUERY: [&str; 2] = [
  "--query-gpu=name,utilization.gpu,temperature.gpu,memory.used,memory.total,fan.speed,power.draw,power.limit",
  "--format=csv,noheader,nounits",
];

pub const SCRIPT: &str = include_str!("gpu.sh");

/// Whether the program that reads them was ended before it was done, so that a list without them says nothing.
pub fn is_late(lines: &[&str]) -> bool {
  lines.contains(&"nvidia @@ late") || lines.contains(&"apple @@ late")
}

pub(crate) fn number_after(line: &str, key: &str) -> Option<f64> {
  let rest = &line[line.find(key)? + key.len()..];
  let end = rest
    .find(|character: char| !character.is_ascii_digit() && character != '.')
    .unwrap_or(rest.len());
  rest[..end].parse().ok()
}

pub fn nvidia(line: &str) -> Option<Gpu> {
  let fields: Vec<&str> = line.split(',').map(str::trim).collect();
  let [name, usage, temperature, used, total, fan, power, limit] = fields[..] else {
    return None;
  };
  let mebibytes = |field: &str| field.parse::<u64>().ok()?.checked_mul(1024 * 1024);
  Some(
    Gpu::new(name, usage.parse().ok()?)
      .with_fan(fan.parse().ok())
      .with_memory_total(mebibytes(total))
      .with_memory_used(mebibytes(used))
      .with_power(power.parse().ok())
      .with_power_limit(limit.parse().ok())
      .with_temperature(temperature.parse().ok()),
  )
}

pub fn parse(lines: &[&str]) -> Vec<Gpu> {
  lines
    .iter()
    .filter_map(|line| {
      let (source, rest) = line.split_once(' ')?;
      match source {
        "amd" => amd(rest),
        "apple" => apple(rest),
        "nvidia" => nvidia(rest),
        _ => None,
      }
    })
    .collect()
}

fn amd(line: &str) -> Option<Gpu> {
  let fields: Vec<&str> = line.split('|').collect();
  let [usage, used, total, temperature, power, limit, fan, fan_max] = fields[..] else {
    return None;
  };
  let number = |field: &str| field.parse::<f64>().ok();
  let fan = number(fan)
    .zip(number(fan_max))
    .filter(|(_, max)| *max > 0.0)
    .map(|(fan, max)| fan / max * 100.0);
  Some(
    Gpu::new("AMD GPU", number(usage)?)
      .with_fan(fan)
      .with_memory_total(total.parse().ok())
      .with_memory_used(used.parse().ok())
      .with_power(number(power).map(|microwatts| microwatts / 1e6))
      .with_power_limit(number(limit).map(|microwatts| microwatts / 1e6))
      .with_temperature(number(temperature).map(|millidegrees| millidegrees / 1000.0)),
  )
}

fn apple(line: &str) -> Option<Gpu> {
  Some(Gpu::new("Apple GPU", number_after(line, "\"Device Utilization %\"=")?))
}

#[cfg(test)]
mod tests {
  use super::*;

  mod parse {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_leaves_out_readings_a_card_does_not_have() {
      let gpus = parse(&[
        "nvidia Tesla P4, 5, 40, 10, 7680, [N/A], [N/A], 75.00",
        "amd 12|100|200|45000||||",
      ]);
      assert_eq!(gpus[0].fan(), None);
      assert_eq!(gpus[0].power(), None);
      assert_eq!(gpus[1].usage(), 12.0);
      assert_eq!(gpus[1].temperature(), Some(45.0));
      assert_eq!(gpus[1].power(), None);
    }

    #[test]
    fn it_leaves_out_a_memory_size_that_is_too_large() {
      let largest = u64::MAX / (1024 * 1024);
      let line = format!("nvidia Tesla P4, 5, 40, {}, {largest}, 30, 90, 200", largest + 1);
      let gpus = parse(&[&line]);
      assert_eq!(gpus[0].memory_used(), None);
      assert_eq!(gpus[0].memory_total(), Some(largest * 1024 * 1024));
      assert_eq!(gpus[0].temperature(), Some(40.0));
    }

    #[test]
    fn it_reads_nvidia_amd_and_apple_lines() {
      let gpus = parse(&[
        "nvidia NVIDIA GeForce RTX 3080 Ti, 78, 85.47, 6461, 12288, 0, 252.56, 350.00",
        "amd 40|1024|4096|61000|35000000|70000000|51|255",
        r#"apple "PerformanceStatistics" = {"Tiler Utilization %"=14,"Device Utilization %"=23,"recoveryCount"=0}"#,
      ]);
      assert_eq!(gpus.len(), 3);
      assert_eq!(gpus[0].name(), "NVIDIA GeForce RTX 3080 Ti");
      assert_eq!(gpus[0].memory_total(), Some(12288 * 1024 * 1024));
      assert_eq!(gpus[0].power(), Some(252.56));
      assert_eq!(gpus[1].fan(), Some(20.0));
      assert_eq!(gpus[1].power(), Some(35.0));
      assert_eq!(gpus[2].usage(), 23.0);
    }
  }
}
