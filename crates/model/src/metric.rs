use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Metric {
  #[default]
  Cpu,
  Gpu,
  Memory,
  Disk,
  Network,
  Load,
}

impl Metric {
  pub const ALL: [Self; 6] = [
    Self::Cpu,
    Self::Gpu,
    Self::Memory,
    Self::Disk,
    Self::Network,
    Self::Load,
  ];
}
