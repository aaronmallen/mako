use std::collections::{HashMap, HashSet};

use mako_model::{Package, Part, Source};

use super::{Frame, System};

/// The places of Homebrew, on Apple chips and on Intel.
const BREW: [&str; 2] = ["brew/opt/homebrew", "brew/usr/local"];
/// What the kinds of snap that only carry others say in their notes.
const SNAP_BASES: [&str; 6] = ["base", "core", "gadget", "kernel", "os", "snapd"];
/// The snaps that hold the libraries of a desktop. Nothing in the list of snaps tells them from others.
const SNAP_LIBRARIES: [&str; 5] = ["gaming-graphics-", "gnome-", "gtk-", "kf", "mesa-"];

/// Reads every package manager that Mako knows on this system. One that the host does not have is missing.
pub fn parse(frame: &Frame) -> Vec<Source<Package>> {
  match frame.system {
    System::Linux => {
      let has_dnf = !frame.lines("dnf").is_empty();
      vec![
        source(frame, "apt", "apt", apt),
        source(frame, "rpm", if has_dnf { "dnf" } else { "rpm" }, |lines| {
          rpm(lines, has_dnf)
        }),
        source(frame, "pacman", "pacman", pacman),
        source(frame, "apk", "apk", apk),
        source(frame, "flatpak", "Flatpak", flatpak),
        source(frame, "snap", "Snap", snap),
      ]
    }
    System::Darwin => mac(frame),
    System::Windows => vec![source(frame, "programs", "Windows", programs)],
  }
}

fn apk(lines: &[&str]) -> Vec<Package> {
  let world: HashSet<&str> = lines
    .iter()
    .filter_map(|line| line.strip_prefix("world "))
    // An entry can also hold a version, a repository, or a `!` for what must stay out.
    .filter_map(|entry| entry.split(['<', '>', '=', '~', '@']).next())
    .collect();
  let mut name = None;
  let mut packages = Vec::new();
  for line in lines {
    if let Some(found) = line.strip_prefix("P:") {
      name = Some(found);
    } else if let Some(version) = line.strip_prefix("V:")
      // Each name counts for one version, or a host could make Mako copy a long one many times.
      && let Some(name) = name.take().filter(|name| !name.starts_with('.'))
    {
      packages.push(Package::new(name, Some(version.to_owned()), Some(world.contains(name))));
    }
  }
  packages
}

fn apt(lines: &[&str]) -> Vec<Package> {
  let native = native(lines);
  let is_marked = lines.contains(&"marked");
  let automatic: HashSet<(&str, &str)> = lines
    .iter()
    .filter_map(|line| line.strip_prefix("auto|")?.split_once('|'))
    .collect();
  lines
    .iter()
    .filter_map(|line| {
      let mut fields = line.splitn(4, '|');
      let (state, name, arch) = (fields.next()?, fields.next()?, fields.next()?);
      let version = fields.next()?;
      // A package that was removed can leave its settings behind, and then only the second letter says so.
      if matches!(state.chars().nth(1), None | Some('c' | 'n')) {
        return None;
      }
      let is_chosen = is_marked.then(|| {
        let own = if arch == "all" { native } else { arch };
        !automatic.contains(&(name, own))
      });
      Some(Package::new(
        with_arch(name, arch, native, ':'),
        Some(version.to_owned()),
        is_chosen,
      ))
    })
    .collect()
}

fn flatpak(lines: &[&str]) -> Vec<Package> {
  lines
    .iter()
    .filter_map(|line| {
      let (kind, rest) = line.split_once('|')?;
      let mut fields = rest.split('\t');
      let (name, version, branch) = (fields.next()?, fields.next()?, fields.next()?);
      let version = Some(version).filter(|version| !version.is_empty()).unwrap_or(branch);
      Some(Package::new(name, Some(version.to_owned()), Some(kind == "app")))
    })
    .collect()
}

/// Takes each app out of `apps` for the first cask that names it, and leaves nothing for the next one.
fn homebrew(lines: &[&str], apps: &mut HashMap<String, Option<Package>>) -> Vec<Package> {
  lines
    .iter()
    .filter_map(|line| {
      let mut fields = line.split('\t');
      let (kind, name, version, detail) = (fields.next()?, fields.next()?, fields.next()?, fields.next()?);
      let is_cask = kind == "cask";
      if let Some(app) = apps.get_mut(detail).filter(|_| is_cask) {
        return app.take();
      }
      Some(Package::new(
        name,
        Some(version.to_owned()),
        Some(is_cask || detail == "yes"),
      ))
    })
    .collect()
}

/// An app that Homebrew installed counts there alone, with the version that it has now. Many update themselves, and
/// Homebrew does not notice.
fn mac(frame: &Frame) -> Vec<Source<Package>> {
  let casks: HashSet<&str> = BREW
    .iter()
    .flat_map(|section| frame.lines(section))
    .filter_map(|line| line.strip_prefix("cask\t")?.split('\t').nth(2))
    .collect();
  let mut brewed = HashMap::new();
  let apps = match frame.part("apps", |lines| Some(programs(lines))) {
    Part::Read(all) => {
      let (theirs, own): (Vec<Package>, Vec<Package>) =
        all.into_iter().partition(|app| casks.contains(app.name().as_str()));
      for app in theirs {
        brewed.entry(app.name().clone()).or_insert(Some(app));
      }
      Part::Read(own)
    }
    part => part,
  };
  let mut brew: Part<Vec<Package>> = Part::Missing;
  // A Mac with an Apple chip can have a second Homebrew for the programs of Intel.
  for section in BREW {
    let packages = frame.part(section, |lines| Some(homebrew(lines, &mut brewed)));
    brew = match (brew, packages) {
      (Part::Read(mut all), Part::Read(more)) => {
        all.extend(more);
        Part::Read(all)
      }
      (failed @ Part::Failed(_), _) => failed,
      (all, Part::Missing) => all,
      (_, packages) => packages,
    };
  }
  vec![
    Source::new("Applications", tidy(apps)),
    Source::new("Homebrew", tidy(brew)),
  ]
}

fn native<'a>(lines: &[&'a str]) -> &'a str {
  lines
    .iter()
    .find_map(|line| line.strip_prefix("native|"))
    .unwrap_or_default()
}

fn pacman(lines: &[&str]) -> Vec<Package> {
  let (chosen, all): (Vec<&str>, Vec<&str>) = lines.iter().partition(|line| line.starts_with("chosen "));
  let chosen: HashSet<&str> = chosen.iter().filter_map(|line| line.strip_prefix("chosen ")).collect();
  all
    .iter()
    .filter_map(|line| line.split_once(' '))
    .map(|(name, version)| Package::new(name, Some(version.to_owned()), Some(chosen.contains(name))))
    .collect()
}

/// Reads a name and a version from each line. Every program that a person installs by hand is one they chose.
fn programs(lines: &[&str]) -> Vec<Package> {
  lines
    .iter()
    .filter_map(|line| {
      let (name, version) = line.split_once('\t')?;
      let version = Some(version.trim()).filter(|version| !version.is_empty());
      Some(Package::new(name, version.map(str::to_owned), Some(true)))
    })
    .collect()
}

fn rpm(lines: &[&str], has_dnf: bool) -> Vec<Package> {
  let native = native(lines);
  // The last word on a package is the one that holds. dnf 5 writes it out and an older one uses a number.
  let reasons: HashMap<&str, &str> = lines
    .iter()
    .filter_map(|line| line.strip_prefix("reason|")?.split_once('|'))
    .collect();
  lines
    .iter()
    .filter(|line| !line.starts_with("reason|"))
    .filter_map(|line| {
      let mut fields = line.splitn(3, '|');
      let (name, arch, version) = (fields.next()?, fields.next()?, fields.next()?);
      // A key that signs packages is no program.
      if name == "gpg-pubkey" {
        return None;
      }
      let reason = reasons.get(format!("{name}.{arch}").as_str());
      // One that dnf does not know was put there with rpm, by hand.
      let is_chosen = reason.is_none_or(|reason| matches!(*reason, "2" | "External User" | "User"));
      Some(Package::new(
        with_arch(name, arch, native, '.'),
        Some(version.to_owned()),
        has_dnf.then_some(is_chosen),
      ))
    })
    .collect()
}

fn snap(lines: &[&str]) -> Vec<Package> {
  lines
    .iter()
    .skip(1)
    .filter_map(|line| {
      let fields: Vec<&str> = line.split_whitespace().collect();
      let (name, version, notes) = (*fields.first()?, *fields.get(1)?, *fields.last()?);
      let is_base = notes.split(',').any(|note| SNAP_BASES.contains(&note));
      let is_library = SNAP_LIBRARIES.iter().any(|prefix| {
        // `gnome-46-2404` is a library and `gnome-calculator` is not.
        let rest = name.strip_prefix(prefix);
        rest.is_some_and(|rest| rest.starts_with(|first: char| first.is_ascii_digit()) || rest == "common-themes")
      });
      Some(Package::new(
        name,
        Some(version.to_owned()),
        Some(!is_base && !is_library),
      ))
    })
    .collect()
}

fn source(frame: &Frame, section: &str, name: &str, read: impl Fn(&[&str]) -> Vec<Package>) -> Source<Package> {
  Source::new(name, tidy(frame.part(section, |lines| Some(read(lines)))))
}

fn tidy(packages: Part<Vec<Package>>) -> Part<Vec<Package>> {
  match packages {
    Part::Read(packages) if packages.is_empty() => Part::Missing,
    Part::Read(mut packages) => {
      packages.sort();
      packages.dedup();
      Part::Read(packages)
    }
    part => part,
  }
}

/// Names the architecture only of a package that is not for that of the host, so that both can be there.
fn with_arch(name: &str, arch: &str, native: &str, mark: char) -> String {
  if arch == native || matches!(arch, "(none)" | "all" | "noarch") {
    name.to_owned()
  } else {
    format!("{name}{mark}{arch}")
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod parse {
    use pretty_assertions::assert_eq;

    use super::*;

    fn package(name: &str, version: &str, is_chosen: Option<bool>) -> Package {
      Package::new(name, Some(version.to_owned()), is_chosen)
    }

    /// The packages of one source, from what the script printed for it.
    fn packages(section: &str, lines: &str) -> (String, Vec<Package>) {
      let text = format!(
        "@@ on Linux\n@@ {section}\n {}\n \n 0\n!\n@@ end\n",
        lines.replace('\n', "\n ")
      );
      let sources = super::super::parse(&Frame::parse(&text).unwrap());
      let source = sources.iter().find(|source| source.items().read().is_some()).unwrap();
      (source.name().clone(), source.items().read().unwrap().clone())
    }

    #[test]
    fn it_finds_no_source_on_a_host_that_has_none() {
      let sources = super::super::parse(&Frame::parse("@@ on Linux\n@@ end").unwrap());
      assert!(
        sources.iter().all(|source| source.items() == &Part::Missing),
        "{sources:?}"
      );
      assert!(!sources.is_empty());
    }

    #[test]
    fn it_reads_a_mac_and_shows_an_app_of_homebrew_once() {
      let text = "@@ on Darwin\n@@ apps\n Firefox\t146.0.1\n Keynote\t14.5\n Odd\t\n Keynote\t14.5\n 0\n\
                  @@ brew/opt/homebrew\n formula\topenssl@3\t3.6.0\tno\n formula\topenssl@3\t3.6.0\tno\n \
                  formula\tripgrep\t15.1.0\tyes\n cask\tfirefox\t145.0\tFirefox\n cask\tfont-hack\t3.003\t\n 0\n@@ end";
      let sources = super::super::parse(&Frame::parse(text).unwrap());
      let named: Vec<_> = sources
        .iter()
        .map(|source| (source.name().as_str(), source.items().clone()))
        .collect();
      assert_eq!(
        named,
        [
          (
            "Applications",
            Part::Read(vec![
              package("Keynote", "14.5", Some(true)),
              Package::new("Odd", None, Some(true)),
            ])
          ),
          (
            "Homebrew",
            Part::Read(vec![
              package("openssl@3", "3.6.0", Some(false)),
              package("Firefox", "146.0.1", Some(true)),
              package("font-hack", "3.003", Some(true)),
              package("ripgrep", "15.1.0", Some(true)),
            ])
          ),
        ]
      );
      let bare = super::super::parse(&Frame::parse("@@ on Darwin\n@@ apps\n 0\n@@ end").unwrap());
      assert!(bare.iter().all(|source| source.items() == &Part::Missing), "{bare:?}");
    }

    #[test]
    fn it_reads_a_windows_host() {
      let text = "@@ on Windows\n@@ programs\n Git\t2.52.0\n Runtime\t14.40\n Runtime\t14.44\n Tool | x\t\n 0\n@@ end";
      let sources = super::super::parse(&Frame::parse(text).unwrap());
      assert_eq!(
        sources[0].items(),
        &Part::Read(vec![
          package("Git", "2.52.0", Some(true)),
          package("Runtime", "14.40", Some(true)),
          package("Runtime", "14.44", Some(true)),
          Package::new("Tool | x", None, Some(true)),
        ])
      );
    }

    #[test]
    fn it_reads_apk_with_its_world_file() {
      let lines = "P:busybox\nV:1.37.0-r30\nP:nginx\nV:1.28.0-r3\nP:.build\nV:20261227.1\nP:zlib\nV:1.3.1-r2\n\
                   world busybox\nworld nginx>1.20@edge\nworld !zlib\nworld .build";
      assert_eq!(
        packages("apk", lines),
        (
          "apk".to_owned(),
          vec![
            package("zlib", "1.3.1-r2", Some(false)),
            package("busybox", "1.37.0-r30", Some(true)),
            package("nginx", "1.28.0-r3", Some(true)),
          ]
        )
      );
    }

    #[test]
    fn it_reads_apt_and_leaves_out_what_was_removed() {
      let lines = "native|amd64\nii |tailscale|amd64|1.78.1\nii |libc6|amd64|2.41-12\nii |libc6|i386|2.41-12\n\
                   rc |htop|amd64|3.4.1-5\nun |ntp|amd64|\nii |tzdata|all|2026b-0\nhi |docker-ce|amd64|5:27.4.0-1\n\
                   iF |man-db|amd64|2.13.1-1\nmarked\nauto|libc6|i386\nauto|tzdata|amd64\nauto|man-db|amd64";
      assert_eq!(
        packages("apt", lines).1,
        [
          package("libc6:i386", "2.41-12", Some(false)),
          package("man-db", "2.13.1-1", Some(false)),
          package("tzdata", "2026b-0", Some(false)),
          package("docker-ce", "5:27.4.0-1", Some(true)),
          package("libc6", "2.41-12", Some(true)),
          package("tailscale", "1.78.1", Some(true)),
        ]
      );
    }

    #[test]
    fn it_reads_both_places_of_homebrew_and_shows_a_shared_app_once() {
      let text = "@@ on Darwin\n@@ apps\n Firefox\t146.0.1\n Firefox\t99.0\n Keynote\t14.5\n 0\n\
                  @@ brew/opt/homebrew\n formula\tFirefox\t1.0\tFirefox\n cask\tfirefox\t145.0\tFirefox\n \
                  cask\tgone\t2.0\tGone\n 0\n@@ brew/usr/local\n cask\tfirefox\t144.0\tFirefox\n \
                  cask\tfirefox-beta\t147.0\tFirefox\n formula\twget\t1.25\tyes\n 0\n@@ end";
      let sources = super::super::parse(&Frame::parse(text).unwrap());
      assert_eq!(
        sources[0].items(),
        &Part::Read(vec![package("Keynote", "14.5", Some(true))])
      );
      assert_eq!(
        sources[1].items(),
        &Part::Read(vec![
          package("Firefox", "1.0", Some(false)),
          package("Firefox", "146.0.1", Some(true)),
          package("gone", "2.0", Some(true)),
          package("wget", "1.25", Some(true)),
        ])
      );
    }

    #[test]
    fn it_reads_dnf_and_keeps_each_kernel() {
      let lines = "native|x86_64\nkernel-core|x86_64|6.12.5-200.fc45\nkernel-core|x86_64|6.12.6-200.fc45\n\
                   htop|x86_64|3.4.1-1.fc45\nglibc|x86_64|2.42-4.fc45\nglibc|i686|2.42-4.fc45\n\
                   gpg-pubkey|(none)|25db7ae0-645bae34\nby-hand|noarch|1.0-1\n\
                   reason|kernel-core.x86_64|Dependency\nreason|htop.x86_64|User\nreason|glibc.x86_64|Group\n\
                   reason|glibc.i686|Weak Dependency";
      let (name, found) = packages("dnf\n yes\n 0\n@@ rpm", lines);
      assert_eq!(name, "dnf");
      assert_eq!(
        found,
        [
          package("glibc", "2.42-4.fc45", Some(false)),
          package("glibc.i686", "2.42-4.fc45", Some(false)),
          package("kernel-core", "6.12.5-200.fc45", Some(false)),
          package("kernel-core", "6.12.6-200.fc45", Some(false)),
          package("by-hand", "1.0-1", Some(true)),
          package("htop", "3.4.1-1.fc45", Some(true)),
        ]
      );
    }

    #[test]
    fn it_reads_one_version_for_each_name_of_apk() {
      let lines = "P:busybox\nV:1.37.0-r30\nV:1.37.0-r31\nV:1.37.0-r32\nV:1.0\nP:zlib\nV:1.3.1-r2";
      assert_eq!(
        packages("apk", lines).1,
        [
          package("busybox", "1.37.0-r30", Some(false)),
          package("zlib", "1.3.1-r2", Some(false)),
        ]
      );
    }

    #[test]
    fn it_reads_pacman() {
      let lines = "linux 6.12.6.arch1-1\nzlib 1:1.3.1-2\nchosen linux";
      assert_eq!(
        packages("pacman", lines).1,
        [
          package("zlib", "1:1.3.1-2", Some(false)),
          package("linux", "6.12.6.arch1-1", Some(true)),
        ]
      );
    }

    #[test]
    fn it_reads_snaps_and_flatpaks_and_chooses_no_runtime() {
      let lines = "Name    Version   Rev    Tracking         Publisher            Notes\n\
                   core24  20261022  2307   latest/stable    canonical**          base\n\
                   gnome-46-2404  0+git.f1cd5fd  153  latest/stable  canonical**  -\n\
                   gnome-calculator  49.0  1040  latest/stable  canonical**  -\n\
                   lxd     6.6       36000  6/stable         canonical**          disabled\n\
                   snapd   2.78      28332  latest/stable    canonical**          snapd";
      assert_eq!(
        packages("snap", lines).1,
        [
          package("core24", "20261022", Some(false)),
          package("gnome-46-2404", "0+git.f1cd5fd", Some(false)),
          package("snapd", "2.78", Some(false)),
          package("gnome-calculator", "49.0", Some(true)),
          package("lxd", "6.6", Some(true)),
        ]
      );
      let lines = "app|Firefox\t146.0\tstable\napp|Notes\t\tstable\nruntime|Mesa\t25.3.1\t25.08";
      assert_eq!(
        packages("flatpak", lines).1,
        [
          package("Mesa", "25.3.1", Some(false)),
          package("Firefox", "146.0", Some(true)),
          package("Notes", "stable", Some(true)),
        ]
      );
    }

    #[test]
    fn it_says_that_rpm_alone_does_not_know_who_chose_a_package() {
      let (name, found) = packages("rpm", "native|x86_64\nbash|x86_64|5.3-1");
      assert_eq!((name.as_str(), found), ("rpm", vec![package("bash", "5.3-1", None)]));
    }
  }
}
