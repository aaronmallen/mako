pub mod orb;

use mako_model::Metric;

use crate::ui::{self, icon::Icon};

pub const fn metric(metric: Metric) -> &'static Icon {
  match metric {
    Metric::Cpu => &ui::icon::CPU,
    Metric::Disk => &ui::icon::DISK,
    Metric::Gpu => &ui::icon::GPU,
    Metric::Latency => &ui::icon::LATENCY,
    Metric::Load => &ui::icon::LOAD,
    Metric::Memory => &ui::icon::MEMORY,
    Metric::Network => &ui::icon::NETWORK,
  }
}
