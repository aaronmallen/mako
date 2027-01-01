use std::collections::{BTreeMap, HashMap};

use mako_model::{Memory, Process, Snapshot, Tasks};

use super::{Counters, Error, Frame};
use crate::{PROCESS_LIMIT, filter, gpu::number_after};

pub fn parse(frame: &Frame, previous: Option<&Counters>) -> Result<(Snapshot, Counters), Error> {
  let seconds = seconds(frame)?;
  let booted = frame
    .lines("uptime")
    .get(1)
    .and_then(|line| number_after(line, "sec = "))
    .unwrap_or(seconds);
  let mut counters = Counters {
    disks: disks(frame.lines("diskio")),
    network: frame
      .lines("network")
      .iter()
      .filter(|line| line.contains("<Link#"))
      .filter_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let bytes = |from_end: usize| fields.get(fields.len().checked_sub(from_end)?)?.parse::<u64>().ok();
        Some((fields.first()?.trim_end_matches('*').to_owned(), (bytes(5)?, bytes(2)?)))
      })
      .collect(),
    seconds,
    ticks: frame
      .lines("ticks")
      .first()
      .map(|line| {
        line
          .split_whitespace()
          .skip(1)
          .map(str::parse)
          .collect::<Result<Vec<u32>, _>>()
          .ok()
          .and_then(|ticks| ticks.try_into().ok())
          .ok_or(Error::Missing("CPU"))
      })
      .transpose()?,
    ..Counters::default()
  };
  let idle = if let Some(ticks) = counters.ticks {
    let before = previous.and_then(|base| base.ticks).unwrap_or(ticks);
    let changes: [u64; 4] = std::array::from_fn(|i| u64::from(ticks[i].wrapping_sub(before[i])));
    let total = changes.iter().sum::<u64>();
    if total == 0 {
      100.0 - previous.map_or(0.0, |base| base.cpu)
    } else {
      100.0 * changes[2] as f64 / total as f64
    }
  } else {
    frame
      .first("cpu")?
      .split(',')
      .find_map(|part| part.trim().strip_suffix("% idle")?.parse::<f64>().ok())
      .ok_or(Error::Missing("CPU"))?
  };
  let cores = value(frame.lines("memory"), "hw.ncpu").unwrap_or(1);
  let load: Vec<f64> = frame
    .first("load")?
    .split_whitespace()
    .filter_map(|field| field.parse().ok())
    .collect();
  let (read, write) = super::disk_rates(&counters, previous);
  counters.cpu = (100.0 - idle).clamp(0.0, 100.0);
  let snapshot = Snapshot::default()
    .with_core_count(cores as usize)
    .with_cpu(counters.cpu)
    .with_disk_read(Some(read))
    .with_disk_write(Some(write))
    .with_interfaces(super::interfaces(&counters, previous))
    .with_load(load.first_chunk().copied())
    .with_memory(memory(frame.lines("memory")))
    .with_uptime((seconds - booted).max(0.0) as u64);
  Ok((snapshot, counters))
}

/// The time of its clock.
pub fn seconds(frame: &Frame) -> Result<f64, Error> {
  match frame.lines("ticks").first() {
    None => super::clock(frame.first("uptime")?),
    Some(line) => super::clock(line),
  }
}

pub fn slow(frame: &Frame) -> Snapshot {
  // `df -Pkl` gives the device of each volume, but not its type.
  let types: HashMap<&str, &str> = frame
    .lines("mounts")
    .iter()
    .filter_map(|line| {
      let (device, rest) = line.split_once(" on ")?;
      Some((device, rest.rsplit_once(" (")?.1.split([',', ')']).next()?))
    })
    .collect();
  let volumes = frame.lines("volumes").iter().map(|line| {
    let device = line.split_whitespace().next().unwrap_or_default();
    let filesystem = types.get(device);
    (
      *line,
      filesystem.and_then(|filesystem| filter::space(filesystem, device)),
    )
  });
  let cores = value(frame.lines("memory"), "hw.ncpu").unwrap_or(1);
  Snapshot::default()
    .with_tasks(Tasks::Processes(Process::busiest(
      processes(frame.lines("processes"), cores as f64),
      PROCESS_LIMIT,
    )))
    .with_volumes(super::volumes(volumes))
}

/// Each disk has a line with its ID, and then one with its numbers.
fn disks(lines: &[&str]) -> BTreeMap<String, (u64, u64)> {
  let mut disks = BTreeMap::new();
  let mut id = "";
  for line in lines {
    if line.starts_with("+-o") {
      id = line
        .split(", ")
        .find_map(|field| field.strip_prefix("id "))
        .unwrap_or_default();
    } else if line.contains("\"Statistics\"") {
      let bytes = |key: &str| number_after(line, key).unwrap_or_default() as u64;
      disks.insert(id.to_owned(), (bytes("\"Bytes (Read)\"="), bytes("\"Bytes (Write)\"=")));
    }
  }
  disks
}

fn memory(lines: &[&str]) -> Memory {
  let page = lines
    .iter()
    .find_map(|line| number_after(line, "page size of "))
    .unwrap_or(16384.0) as u64;
  let pages: HashMap<&str, u64> = lines
    .iter()
    .filter_map(|line| {
      let (name, count) = line.split_once(':')?;
      Some((name, count.trim().trim_end_matches('.').parse::<u64>().ok()? * page))
    })
    .collect();
  let field = |name: &str| pages.get(name).copied().unwrap_or_default();
  let swap = lines.iter().find(|line| line.starts_with("vm.swapusage"));
  let mebibytes = |key: &str| {
    swap
      .and_then(|line| number_after(line, key))
      .map_or(0, |size| (size * 1024.0 * 1024.0) as u64)
  };
  let total = value(lines, "hw.memsize").unwrap_or_default();
  let used = field("Anonymous pages").saturating_sub(field("Pages purgeable"))
    + field("Pages wired down")
    + field("Pages occupied by compressor");
  let free = field("Pages free");
  Memory::default()
    .with_cached(total.saturating_sub(used).saturating_sub(free))
    .with_swap_total(mebibytes("total = "))
    .with_swap_used(mebibytes("used = "))
    .with_total(total)
    .with_used(used)
}

fn processes(lines: &[&str], cores: f64) -> Vec<Process> {
  lines
    .iter()
    .filter_map(|line| {
      let mut fields = line.split_whitespace();
      let pid = fields.next()?.parse().ok()?;
      let user = fields.next()?;
      let cpu: f64 = fields.next()?.parse().ok()?;
      let memory: u64 = fields.next()?.parse().ok()?;
      let name = fields.collect::<Vec<_>>().join(" ");
      Some(Process::new(pid, name, user, cpu / cores, memory * 1024))
    })
    .collect()
}

fn value(lines: &[&str], name: &str) -> Option<u64> {
  lines
    .iter()
    .find_map(|line| line.strip_prefix(name)?.strip_prefix(':')?.trim().parse().ok())
}
