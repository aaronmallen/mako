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

/// What mounts that share their space have in common, or nothing when the device does not tell.
pub fn space(filesystem: &str, device: &str) -> Option<String> {
  if filesystem == "apfs" {
    // All volumes of a container share its space: "/dev/disk3s1s1" and "/dev/disk3s5" are both in "disk3".
    let rest = device.split_once("/dev/disk")?.1;
    let number: String = rest.chars().take_while(char::is_ascii_digit).collect();
    return (!number.is_empty()).then(|| format!("disk{number}"));
  }
  // All FUSE mounts can name the first, and the second is another name of a disk.
  let is_disk = device.starts_with("/dev/") && !["/dev/fuse", "/dev/root"].contains(&device);
  // ZFS names the dataset, each of which has numbers of its own.
  (is_disk || filesystem == "zfs").then(|| device.to_owned())
}

/// Takes each volume with its `space`. Two volumes of which one has none are the same when their numbers are equal.
pub fn volumes(mut all: Vec<(Volume, Option<String>)>) -> Vec<Volume> {
  all.retain(|(volume, _)| volume.total() > 0);
  // One filesystem can have many mounts, and the shortest name is the one that people know.
  all.sort_by(|(left, _), (right, _)| (left.name().len(), left.name()).cmp(&(right.name().len(), right.name())));
  let is_same = |(left, left_space): &(Volume, Option<String>), (right, right_space): &(Volume, Option<String>)| {
    if left_space.is_some() && right_space.is_some() {
      left_space == right_space
    } else {
      (left.total(), left.used()) == (right.total(), right.used())
    }
  };
  let kept = all.iter().enumerate();
  let kept = kept.filter(|(index, volume)| !all[..*index].iter().any(|before| is_same(before, volume)));
  kept.map(|(_, (volume, _))| volume.clone()).collect()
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

  mod space {
    use pretty_assertions::assert_eq;

    #[test]
    fn it_names_nothing_when_the_device_does_not_tell() {
      for (filesystem, device) in [
        ("NTFS", "Data"),
        ("ext4", "/dev/root"),
        ("fuse", "/dev/fuse"),
        ("overlay", "overlay"),
        ("virtiofs", "share"),
      ] {
        assert_eq!(super::super::space(filesystem, device), None, "{device}");
      }
    }

    #[test]
    fn it_names_the_container_of_apfs_alone() {
      for (filesystem, device, expected) in [
        ("apfs", "/dev/disk3s1s1", Some("disk3")),
        ("apfs", "/dev/disk3s5", Some("disk3")),
        ("apfs", "/dev/disk31s5", Some("disk31")),
        ("apfs", "com.apple.TimeMachine.backup@/dev/disk3s5", Some("disk3")),
        ("apfs", "Backup", None),
        ("exfat", "/dev/disk4s1", Some("/dev/disk4s1")),
        ("exfat", "/dev/disk4s2", Some("/dev/disk4s2")),
      ] {
        assert_eq!(super::super::space(filesystem, device).as_deref(), expected, "{device}");
      }
    }

    #[test]
    fn it_names_the_device_or_the_dataset() {
      for (filesystem, device) in [
        ("btrfs", "/dev/mapper/root"),
        ("ext4", "/dev/sda1"),
        ("zfs", "tank/media"),
      ] {
        assert_eq!(super::super::space(filesystem, device).as_deref(), Some(device));
      }
    }
  }

  mod volumes {
    use pretty_assertions::assert_eq;

    use super::*;

    /// The names of those that show, each given by its name, its device and its used space of 1000.
    fn shown(filesystem: &str, all: &[(&str, &str, u64)]) -> Vec<String> {
      let all = all.iter().map(|(name, device, used)| {
        let space = super::super::space(filesystem, device);
        (Volume::new(*name, *used, 1000), space)
      });
      let kept = super::super::volumes(all.collect());
      kept.iter().map(|volume| volume.name().clone()).collect()
    }

    #[test]
    fn it_counts_one_filesystem_mounted_many_times_once() {
      let kept = [
        Volume::new("/home", 40, 100),
        Volume::new("/", 40, 100),
        Volume::new("/media", 10, 900),
        Volume::new("/empty", 0, 0),
        Volume::new("/b", 10, 100),
        Volume::new("/a", 40, 900),
      ];
      let kept = super::super::volumes(kept.map(|volume| (volume, None)).to_vec());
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

    #[test]
    fn it_goes_by_equal_numbers_when_one_names_no_device() {
      for (first, second) in [("/dev/root", "/dev/sda1"), ("/dev/sda1", "/dev/root")] {
        assert_eq!(shown("ext4", &[("/", first, 40), ("/srv", second, 40)]), ["/"]);
        assert_eq!(shown("ext4", &[("/", first, 40), ("/srv", second, 41)]), ["/", "/srv"]);
      }
    }

    #[test]
    fn it_shows_one_mount_of_a_device_whatever_the_numbers_say() {
      let disk = "/dev/sda2";
      assert_eq!(shown("btrfs", &[("/home", disk, 41), ("/", disk, 40)]), ["/"]);
      assert_eq!(shown("ext4", &[("/srv/files", disk, 41), ("/srv", disk, 40)]), ["/srv"]);
      let volumes = [("/Volumes/work", "/dev/disk3s7", 41), ("/", "/dev/disk3s1s1", 40)];
      assert_eq!(shown("apfs", &volumes), ["/"]);
    }

    #[test]
    fn it_shows_two_disks_with_equal_numbers() {
      for (filesystem, first, second) in [
        ("apfs", "/dev/disk4s1", "/dev/disk5s1"),
        ("exfat", "/dev/disk4s1", "/dev/disk4s2"),
        ("ext4", "/dev/sda1", "/dev/sdb1"),
        ("zfs", "tank/a", "tank/b"),
      ] {
        assert_eq!(
          shown(filesystem, &[("/a", first, 40), ("/b", second, 40)]),
          ["/a", "/b"]
        );
      }
    }

    #[test]
    fn it_shows_windows_drives_as_before() {
      // Windows gives the label of a drive, and two can have the same.
      let drives = [("C:\\", "", 40), ("D:\\", "Data", 10), ("E:\\", "Data", 20)];
      assert_eq!(shown("NTFS", &drives), ["C:\\", "D:\\", "E:\\"]);
      let equal = [("C:\\", "", 40), ("D:\\", "Data", 40)];
      assert_eq!(shown("NTFS", &equal), ["C:\\"]);
    }
  }
}
