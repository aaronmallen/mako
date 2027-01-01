use std::collections::{BTreeMap, HashMap};

use mako_model::{Memory, Process, Snapshot, Tasks};

use super::{Counters, Error, Frame};
use crate::{PROCESS_LIMIT, cores, filter};

/// Reads the numbers that the system has at hand.
pub fn quick(frame: &Frame, previous: Option<&Counters>) -> Result<(Snapshot, Counters), Error> {
  let now = Counters {
    busy: busy(frame.lines("stat")),
    disks: disks(frame.lines("diskio")),
    network: frame
      .lines("network")
      .iter()
      .filter_map(|line| {
        let (name, rest) = line.split_once(':')?;
        let fields: Vec<u64> = rest.split_whitespace().filter_map(|field| field.parse().ok()).collect();
        Some((name.trim().to_owned(), (*fields.first()?, *fields.get(8)?)))
      })
      .collect(),
    seconds: seconds(frame)?,
    ..Counters::default()
  };
  if now.busy.is_empty() {
    return Err(Error::Missing("CPU"));
  }
  let usage: Vec<f64> = now
    .busy
    .iter()
    .enumerate()
    .map(|(index, (busy, total))| {
      // A core that is new counts from here on.
      let (before_busy, before_total) = previous
        .and_then(|previous| previous.busy.get(index))
        .copied()
        .unwrap_or((*busy, *total));
      let elapsed = total.saturating_sub(before_total);
      if elapsed == 0 {
        return 0.0;
      }
      (busy.saturating_sub(before_busy) as f64 / elapsed as f64 * 100.0).min(100.0)
    })
    .collect();
  let (read, write) = super::disk_rates(&now, previous);
  let load = numbers(frame.first("load")?);
  let snapshot = Snapshot::default()
    .with_core_count(usage.len() - 1)
    .with_cores(usage[1..].to_vec())
    .with_cpu(usage[0])
    .with_disk_read(Some(read))
    .with_disk_write(Some(write))
    .with_interfaces(super::interfaces(&now, previous))
    .with_load(load.first_chunk().copied())
    .with_memory(memory(frame.lines("memory")))
    .with_uptime(now.seconds as u64);
  Ok((snapshot, now))
}

/// The time since the host started.
pub fn seconds(frame: &Frame) -> Result<f64, Error> {
  super::clock(frame.first("uptime")?)
}

/// Reads the tasks, the temperatures and the volumes, and leaves the rest of the snapshot empty.
pub fn slow(frame: &Frame, previous: Option<&Counters>) -> Result<(Snapshot, Counters), Error> {
  // The first line is that of the whole host. Only the quick numbers need the cores.
  let busy = busy(frame.lines("stat").get(..1).unwrap_or_default());
  let total = busy.first().ok_or(Error::Missing("CPU"))?.1;
  let before = previous
    .and_then(|previous| previous.busy.first())
    .map_or(0, |busy| busy.1);
  let (processes, counters) = processes(frame, previous, total.saturating_sub(before).max(1));
  let snapshot = Snapshot::default()
    .with_temperatures(
      temperature(frame.lines("temperature")),
      cores::temperatures(frame.lines("cores").iter().copied()),
    )
    .with_tasks(Tasks::Processes(Process::busiest(processes, PROCESS_LIMIT)))
    .with_volumes(super::volumes(frame.lines("volumes").iter().filter_map(|line| {
      let (device, rest) = line.split_once(' ')?;
      Some((rest, filter::space(rest.split_whitespace().next()?, device)))
    })));
  let now = Counters {
    busy,
    processes: counters,
    seconds: seconds(frame)?,
    ..Counters::default()
  };
  Ok((snapshot, now))
}

fn busy(lines: &[&str]) -> Vec<(u64, u64)> {
  lines
    .iter()
    .map(|line| {
      let ticks: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .take(8)
        .filter_map(|field| field.parse().ok())
        .collect();
      let total = ticks.iter().sum::<u64>();
      let idle = ticks.iter().skip(3).take(2).sum::<u64>();
      (total - idle, total)
    })
    .collect()
}

fn disks(lines: &[&str]) -> BTreeMap<String, (u64, u64)> {
  lines
    .iter()
    .filter_map(|line| {
      let fields: Vec<&str> = line.split_whitespace().collect();
      let bytes = |index: usize| fields.get(index)?.parse::<u64>().ok()?.checked_mul(512);
      let name = *fields.get(2)?;
      is_whole_disk(name).then_some((name.to_owned(), (bytes(5)?, bytes(9)?)))
    })
    .collect()
}

fn is_whole_disk(name: &str) -> bool {
  let lettered = ["hd", "sd", "vd", "xvd"]
    .iter()
    .filter_map(|prefix| name.strip_prefix(prefix))
    .any(|rest| rest.chars().all(|character| character.is_ascii_lowercase()));
  let numbered = ["mmcblk", "nvme"].iter().any(|prefix| name.starts_with(prefix))
    && !name.contains('p')
    && !name.contains("boot")
    && !name.contains("rpmb");
  lettered || numbered
}

fn memory(lines: &[&str]) -> Memory {
  let fields: HashMap<&str, u64> = lines
    .iter()
    .filter_map(|line| {
      let (name, value) = line.split_once(':')?;
      Some((name, value.split_whitespace().next()?.parse::<u64>().ok()? * 1024))
    })
    .collect();
  let field = |name: &str| fields.get(name).copied().unwrap_or_default();
  let available = field("MemAvailable").max(field("MemFree"));
  Memory::default()
    .with_cached(available - field("MemFree"))
    .with_swap_total(field("SwapTotal"))
    .with_swap_used(field("SwapTotal").saturating_sub(field("SwapFree")))
    .with_total(field("MemTotal"))
    .with_used(field("MemTotal").saturating_sub(available))
}

fn numbers(line: &str) -> Vec<f64> {
  line.split_whitespace().filter_map(|field| field.parse().ok()).collect()
}

fn processes(frame: &Frame, previous: Option<&Counters>, elapsed: u64) -> (Vec<Process>, HashMap<u32, u64>) {
  let users: HashMap<u32, &str> = frame
    .lines("users")
    .iter()
    .filter_map(|line| {
      let mut fields = line.split_whitespace();
      Some((fields.next()?.parse().ok()?, fields.next()?))
    })
    .collect();
  let page = frame
    .lines("pagesize")
    .first()
    .and_then(|size| size.parse::<u64>().ok())
    .unwrap_or(4096);
  let mut counters = HashMap::new();
  let processes = frame
    .lines("processes")
    .iter()
    .filter_map(|line| {
      // The script puts a space before each line.
      let (pid, rest) = line.trim_start().split_once(" (")?;
      let (name, rest) = rest.rsplit_once(") ")?;
      let pid = pid.parse().ok()?;
      let mut fields = rest.split_whitespace();
      let mut field = |skipped: usize| fields.nth(skipped)?.parse::<u64>().ok();
      let ticks = field(11)? + field(0)?;
      counters.insert(pid, ticks);
      let before = previous
        .and_then(|previous| previous.processes.get(&pid))
        .copied()
        .unwrap_or(ticks);
      Some(Process::new(
        pid,
        name,
        users.get(&pid).copied().unwrap_or_default(),
        ticks.saturating_sub(before) as f64 / elapsed as f64 * 100.0,
        field(8)? * page,
      ))
    })
    .collect();
  (processes, counters)
}

fn temperature(lines: &[&str]) -> Option<f64> {
  ["coretemp", "k10temp", "zenpower", "cpu_thermal", "zone"]
    .iter()
    .find_map(|sensor| {
      // A host has one for each CPU.
      lines
        .iter()
        .filter_map(|line| {
          let (name, value) = line.split_once(' ')?;
          (name == *sensor).then(|| value.parse::<f64>().ok())?
        })
        .filter(|value| value.is_finite() && *value > 0.0)
        .reduce(f64::max)
    })
    .map(|millidegrees| millidegrees / 1000.0)
}

#[cfg(test)]
mod tests {
  use super::*;

  mod disks {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_leaves_out_a_disk_whose_count_is_too_large() {
      let largest = u64::MAX / 512;
      let line = |name: &str, read: u64, written: u64| format!("8 0 {name} 1 0 {read} 0 1 0 {written} 0");
      let lines = [
        line("sda", largest, 1),
        line("sdb", largest + 1, 1),
        line("sdc", 1, largest + 1),
      ];
      let disks = super::super::disks(&lines.each_ref().map(String::as_str));
      assert_eq!(disks, BTreeMap::from([("sda".to_owned(), (largest * 512, 512))]));
    }
  }

  mod temperature {
    use pretty_assertions::assert_eq;

    #[test]
    fn it_takes_the_hottest_cpu_and_passes_over_a_bad_reading() {
      let lines = [
        "nvme 90000",
        "coretemp 51000",
        "coretemp 61000",
        "coretemp ",
        "zone 70000",
      ];
      assert_eq!(super::super::temperature(&lines), Some(61.0));
      for bad in ["coretemp 0", "coretemp NaN", "coretemp "] {
        assert_eq!(super::super::temperature(&[bad, "zone 40000"]), Some(40.0), "{bad}");
        assert_eq!(super::super::temperature(&[bad]), None, "{bad}");
      }
    }
  }
}
