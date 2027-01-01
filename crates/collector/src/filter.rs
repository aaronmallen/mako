use std::collections::HashSet;

use mako_model::{Interface, Volume};

pub fn interfaces(all: Vec<Interface>) -> Vec<Interface> {
  let (physical, rest): (Vec<_>, Vec<_>) = all
    .into_iter()
    .filter(|interface| !is_loopback(interface.name()))
    .partition(|interface| !is_virtual(interface.name()));
  let mut kept = if physical.is_empty() { rest } else { physical };
  kept.sort_by(|left, right| left.name().cmp(right.name()));
  kept
}

pub fn is_storage(filesystem: &str, mount: &str) -> bool {
  let pseudo = [
    "autofs", "cifs", "devfs", "devtmpfs", "efivarfs", "fuse.", "nfs", "none", "nullfs", "overlay", "ramfs", "smb",
    "squashfs", "tmpfs",
  ];
  // One that ends in a slash hides only what is below it.
  let system = [
    "/System/Volumes/",
    "/boot",
    "/dev",
    "/efi",
    "/private/var/vm",
    "/run",
    "/snap/",
    "/var/lib/docker/",
    "/var/lib/kubelet/",
  ];
  let is_in = |place: &&str| {
    let rest = mount.strip_prefix(*place);
    rest.is_some_and(|rest| place.ends_with('/') || rest.is_empty() || rest.starts_with('/'))
  };
  !system.iter().any(is_in) && !pseudo.iter().any(|prefix| filesystem.starts_with(prefix))
}

pub fn volumes(mut all: Vec<Volume>) -> Vec<Volume> {
  all.retain(|volume| volume.total() > 0);
  all.sort_by(|left, right| (left.name().len(), left.name()).cmp(&(right.name().len(), right.name())));
  // One filesystem can have many mounts, and the shortest name is the one that people know.
  let mut seen = HashSet::new();
  all.retain(|volume| seen.insert((volume.total(), volume.used())));
  all
}

fn is_loopback(name: &str) -> bool {
  name == "lo" || name == "lo0" || name.starts_with("Loopback")
}

fn is_virtual(name: &str) -> bool {
  [
    "anpi",
    "ap1",
    "awdl",
    "bond",
    "br-",
    "bridge",
    "cali",
    "cni",
    "docker",
    "dummy",
    "flannel",
    "gif",
    "llw",
    "podman",
    "stf",
    "tailscale",
    "tap",
    "tun",
    "utun",
    "vEthernet",
    "veth",
    "virbr",
    "vmenet",
    "vnet",
    "wg",
    "zt",
  ]
  .iter()
  .any(|prefix| name.starts_with(prefix))
}

#[cfg(test)]
mod tests {
  use super::*;

  mod interfaces {
    use pretty_assertions::assert_eq;

    use super::*;

    fn names(names: &[&str]) -> Vec<String> {
      super::super::interfaces(names.iter().map(|name| Interface::new(*name, 0.0, 0.0)).collect())
        .iter()
        .map(|interface| interface.name().clone())
        .collect()
    }

    #[test]
    fn it_drops_bridges_and_tunnels_that_would_count_traffic_twice() {
      assert_eq!(names(&["veth1", "eth0", "docker0", "lo", "tailscale0"]), ["eth0"]);
    }

    #[test]
    fn it_gives_the_same_order_whatever_the_host_lists_first() {
      assert_eq!(names(&["wlan0", "eth1", "lo", "eth0"]), ["eth0", "eth1", "wlan0"]);
    }

    #[test]
    fn it_keeps_virtual_interfaces_when_a_host_has_no_others() {
      assert_eq!(names(&["lo", "wg0"]), ["wg0"]);
    }
  }

  mod is_storage {
    use pretty_assertions::assert_eq;

    use super::*;

    /// Those of the mounts that hold files of a person.
    fn shown<'a>(mounts: &[&'a str]) -> Vec<&'a str> {
      let mounts = mounts.iter().filter(|mount| is_storage("ext4", mount));
      mounts.copied().collect()
    }

    #[test]
    fn it_hides_a_system_mount_and_all_below_it() {
      let mounts = [
        "/boot",
        "/boot/efi",
        "/dev/shm",
        "/run/user/1000",
        "/snap/core24/1",
        // It shares its space with "/".
        "/System/Volumes/Data",
        "/System/Volumes/VM",
      ];
      assert_eq!(shown(&mounts), [""; 0]);
    }

    #[test]
    fn it_shows_a_mount_whose_name_only_starts_like_one() {
      let mounts = [
        "/bootstrap",
        "/development",
        "/efiles",
        "/runtime",
        "/var/lib/docker",
        "/System/Volumes",
      ];
      assert_eq!(shown(&mounts), mounts);
    }
  }

  mod volumes {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_counts_one_filesystem_mounted_many_times_once() {
      let kept = super::super::volumes(vec![
        Volume::new("/home", 40, 100),
        Volume::new("/", 40, 100),
        Volume::new("/media", 10, 900),
        Volume::new("/empty", 0, 0),
        Volume::new("/b", 10, 100),
        Volume::new("/a", 40, 900),
      ]);
      assert_eq!(
        kept,
        [
          Volume::new("/", 40, 100),
          Volume::new("/a", 40, 900),
          Volume::new("/b", 10, 100),
          Volume::new("/media", 10, 900),
        ]
      );
    }
  }
}
