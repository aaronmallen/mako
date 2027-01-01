use std::{
  collections::{BTreeMap, BTreeSet, HashMap},
  fs,
  path::Path,
};

#[derive(Default)]
struct Chip<'a> {
  /// What each sensor measures, by its name, such as `temp2`.
  inputs: HashMap<&'a str, &'a str>,
  /// What each sensor is for, by the same name.
  labels: HashMap<&'a str, &'a str>,
}

impl<'a> Chip<'a> {
  /// The package whose cores it measures.
  fn package(&self) -> Option<&'a str> {
    self.labels.values().find_map(|label| {
      // An older Linux says "Physical".
      let id = label.strip_prefix("Package id ");
      id.or_else(|| label.strip_prefix("Physical id "))
    })
  }
}

/// Reads the temperature of each core of this computer from `/sys`, where only Linux has something.
pub fn read(sys: &Path) -> Vec<Option<f64>> {
  let names = |folder: &str| -> Vec<String> {
    let files = fs::read_dir(sys.join(folder)).into_iter().flatten().flatten();
    files.filter_map(|file| file.file_name().into_string().ok()).collect()
  };
  let text = |file: &str| fs::read_to_string(sys.join(file)).ok();
  let chips = names("class/hwmon")
    .into_iter()
    .map(|name| format!("class/hwmon/{name}"));
  let mut files: Vec<String> = chips
    .filter(|chip| text(&format!("{chip}/name")).is_some_and(|name| name.trim() == "coretemp"))
    .flat_map(|chip| names(&chip).into_iter().map(move |file| format!("{chip}/{file}")))
    .filter(|file| file.ends_with("_input") || file.ends_with("_label"))
    .collect();
  if files.is_empty() {
    return Vec::new();
  }
  for cpu in names("devices/system/cpu") {
    files.extend(["core_id", "physical_package_id"].map(|id| format!("devices/system/cpu/{cpu}/topology/{id}")));
  }
  let lines: Vec<String> = files
    .iter()
    .filter_map(|file| Some(format!("{file}:{}", text(file)?.trim())))
    .collect();
  temperatures(lines.iter().map(String::as_str))
}

/// The temperature of each core that is on, in °C and in the order of their numbers. Each line has the path of a file
/// and what it says, such as `/sys/class/hwmon/hwmon2/temp3_label:Core 1`.
pub fn temperatures<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<Option<f64>> {
  let mut chips: HashMap<&str, Chip> = HashMap::new();
  let mut cores: BTreeMap<u32, &str> = BTreeMap::new();
  let mut packages: HashMap<u32, &str> = HashMap::new();
  for line in lines {
    let Some((path, value)) = line.split_once(':') else {
      continue;
    };
    let Some((folder, file)) = path.rsplit_once('/') else {
      continue;
    };
    let cpu = || folder.strip_suffix("/topology")?.rsplit_once("/cpu")?.1.parse().ok();
    if let Some(sensor) = file.strip_suffix("_input") {
      chips.entry(folder).or_default().inputs.insert(sensor, value);
    } else if let Some(sensor) = file.strip_suffix("_label") {
      chips.entry(folder).or_default().labels.insert(sensor, value);
    } else if let Some(cpu) = cpu() {
      match file {
        "core_id" => cores.insert(cpu, value),
        "physical_package_id" => packages.insert(cpu, value),
        _ => None,
      };
    }
  }
  let all: BTreeSet<&str> = packages.values().copied().collect();
  // shortcut: a chip that does not name its package counts only on a host with one, until somebody with two such old
  // CPUs asks.
  let only = all.first().copied().filter(|_| all.len() == 1);
  let mut found = HashMap::new();
  for chip in chips.values() {
    let Some(package) = chip.package().or(only) else {
      continue;
    };
    for (sensor, label) in &chip.labels {
      if let Some(core) = label.strip_prefix("Core ")
        && let Some(millidegrees) = chip.inputs.get(sensor).and_then(|value| value.parse::<f64>().ok())
      {
        found.insert((package, core), millidegrees / 1000.0);
      }
    }
  }
  cores
    .iter()
    .map(|(cpu, core)| found.get(&(*packages.get(cpu)?, *core)).copied())
    .collect()
}

/// The temperatures of `two_packages`.
#[cfg(test)]
pub(crate) const TWO_PACKAGES: [Option<f64>; 8] = [
  Some(51.0),
  Some(61.0),
  None,
  Some(62.0),
  Some(51.0),
  Some(61.0),
  None,
  Some(62.0),
];

/// The files of a host with two CPUs of two cores, each with two threads, and a gap in the IDs of the cores. One core has
/// no sensor. A disk has a sensor too.
#[cfg(test)]
pub(crate) fn two_packages() -> Vec<(String, String)> {
  let mut files = vec![
    ("class/hwmon/hwmon0/name".into(), "nvme".into()),
    ("class/hwmon/hwmon0/temp1_input".into(), "99000".into()),
    ("class/hwmon/hwmon0/temp1_label".into(), "Core 0".into()),
  ];
  for (chip, package, sensors) in [
    (1, 1, &[(2, "Core 0", "61000"), (6, "Core 4", "62000")][..]),
    (2, 0, &[(2, "Core 0", "51000")][..]),
  ] {
    let folder = format!("class/hwmon/hwmon{chip}");
    files.push((format!("{folder}/name"), "coretemp".into()));
    files.push((format!("{folder}/temp1_input"), "50000".into()));
    files.push((format!("{folder}/temp1_label"), format!("Package id {package}")));
    for (sensor, label, heat) in sensors {
      files.push((format!("{folder}/temp{sensor}_input"), (*heat).into()));
      files.push((format!("{folder}/temp{sensor}_label"), (*label).into()));
    }
  }
  let topology = [(0, 0), (1, 0), (0, 4), (1, 4)];
  for (cpu, (package, core)) in topology.into_iter().cycle().take(12).enumerate() {
    // Two threads for each core, and numbers that a sort by text gets wrong.
    if (4..8).contains(&cpu) {
      continue;
    }
    let folder = format!("devices/system/cpu/cpu{cpu}/topology");
    files.push((format!("{folder}/core_id"), core.to_string()));
    files.push((format!("{folder}/physical_package_id"), package.to_string()));
  }
  files
}

/// Writes a folder like `/sys` with these files.
#[cfg(test)]
pub(crate) fn write_sys(files: &[(String, String)]) -> tempfile::TempDir {
  let sys = tempfile::tempdir().unwrap();
  for (file, text) in files {
    let path = sys.path().join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("{text}\n")).unwrap();
  }
  sys
}

#[cfg(test)]
mod tests {
  use super::*;

  mod read {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_reads_nothing_on_a_host_with_one_sensor() {
      let files = [
        ("class/hwmon/hwmon0/name", "k10temp"),
        ("class/hwmon/hwmon0/temp1_input", "51000"),
        ("class/hwmon/hwmon0/temp1_label", "Tctl"),
        ("devices/system/cpu/cpu0/topology/core_id", "0"),
        ("devices/system/cpu/cpu0/topology/physical_package_id", "0"),
      ];
      let sys = write_sys(&files.map(|(file, text)| (file.into(), text.into())));
      assert_eq!(super::super::read(sys.path()), []);
      assert_eq!(super::super::read(&sys.path().join("none")), []);
    }

    #[test]
    fn it_reads_two_packages() {
      let sys = write_sys(&two_packages());
      assert_eq!(super::super::read(sys.path()), TWO_PACKAGES);
    }
  }

  mod temperatures {
    use pretty_assertions::assert_eq;

    const CORES: &str = "/cpu/cpu0/topology/core_id:0\n/cpu/cpu0/topology/physical_package_id:0\n\
                         /cpu/cpu1/topology/core_id:1\n/cpu/cpu1/topology/physical_package_id:0\n";

    fn read(text: &str) -> Vec<Option<f64>> {
      super::super::temperatures(text.lines())
    }

    #[test]
    fn it_leaves_the_others_alone_when_one_cannot_be_read() {
      let sensors =
        "/a/temp2_label:Core 0\n/a/temp2_input:warm\n/a/temp3_label:Core 1\n/a/temp3_input:40000\nno path\n";
      assert_eq!(read(&format!("{sensors}{CORES}")), [None, Some(40.0)]);
    }

    #[test]
    fn it_takes_a_chip_without_a_package_only_on_a_host_with_one() {
      let sensor = "/a/temp2_label:Core 1\n/a/temp2_input:40000\n";
      assert_eq!(read(&format!("{sensor}{CORES}")), [None, Some(40.0)]);
      let two = CORES.replace(
        "cpu0/topology/physical_package_id:0",
        "cpu0/topology/physical_package_id:1",
      );
      assert_eq!(read(&format!("{sensor}{two}")), [None, None]);
      let named = format!("/a/temp1_label:Physical id 0\n{sensor}{two}");
      assert_eq!(read(&named), [None, Some(40.0)]);
    }
  }
}
