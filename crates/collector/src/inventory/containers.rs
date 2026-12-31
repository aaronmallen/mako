use std::{collections::HashMap, net::IpAddr};

use mako_model::{Container, Part, Port, Source};
use serde::Deserialize;

use super::{Frame, ports};

/// One place where a container listens on the host.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Binding {
  host_ip: String,
  host_port: String,
}

pub fn parse(frame: &Frame) -> Vec<Source<Container>> {
  ["Docker", "Podman"]
    .into_iter()
    .map(|name| Source::new(name, read(frame, &name.to_lowercase())))
    .collect()
}

fn container(line: &str) -> Option<Container> {
  let mut fields = line.splitn(5, '|');
  let (name, image, digest) = (fields.next()?, fields.next()?, fields.next()?);
  let is_running = fields.next()? == "true";
  // Docker gives nothing at all for one that never ran.
  let bindings: Option<HashMap<String, Option<Vec<Binding>>>> = serde_json::from_str(fields.next()?).ok()?;
  let digest = if digest.starts_with("sha256:") {
    digest.to_owned()
  } else {
    format!("sha256:{digest}")
  };
  let (image, version) = image_and_tag(image);
  // Tomorrow the same tag can name another image, and a container with no tag tells nothing else.
  let is_moving = version.as_deref().is_none_or(|version| version == "latest");
  Some(
    Container::default()
      .with_digest(is_moving.then_some(digest))
      .with_image(image)
      .with_is_running(is_running)
      .with_name(name.trim_start_matches('/').to_owned())
      .with_ports(host_ports(bindings.unwrap_or_default()))
      .with_version(version),
  )
}

fn host_ports(bindings: HashMap<String, Option<Vec<Binding>>>) -> Vec<Port> {
  let listeners = bindings.into_iter().flat_map(|(inner, bindings)| {
    let protocol = inner.split('/').nth(1).and_then(ports::protocol);
    bindings.into_iter().flatten().filter_map(move |binding| {
      let address = if binding.host_ip.is_empty() {
        IpAddr::from([0, 0, 0, 0])
      } else {
        binding.host_ip.parse().ok()?
      };
      Some(ports::Listener {
        address,
        number: binding.host_port.parse().ok()?,
        program: None,
        protocol: protocol?,
      })
    })
  });
  ports::join(listeners.collect())
}

/// Takes the tag off an image, or nothing from a container that was made from an image with no name.
fn image_and_tag(image: &str) -> (Option<String>, Option<String>) {
  if image.is_empty() || image.starts_with("sha256:") {
    return (None, None);
  }
  let image = image.split('@').next().unwrap_or(image);
  // A colon before the last slash is the port of a registry.
  let start = image.rfind('/').map_or(0, |slash| slash + 1);
  match image[start..].split_once(':') {
    Some((name, tag)) => (Some(format!("{}{name}", &image[..start])), Some(tag.to_owned())),
    None => (Some(image.to_owned()), None),
  }
}

fn read(frame: &Frame, section: &str) -> Part<Vec<Container>> {
  let part = frame.try_part(section, |lines| {
    // Without the row that Mako cannot read, its container would look removed.
    let containers = lines.iter().map(|line| container(line)).collect::<Option<Vec<_>>>();
    let mut containers = containers.ok_or("Mako cannot read the list of containers")?;
    containers.sort_by(|left, right| left.name().cmp(right.name()));
    Ok((!containers.is_empty()).then_some(containers))
  });
  match part {
    Part::Failed(reason) => {
      let complaint = reason.to_lowercase();
      if complaint.contains("permission denied") || complaint.contains("access is denied") {
        Part::NoAccess(reason)
      } else {
        Part::Failed(reason)
      }
    }
    part => part,
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod parse {
    use mako_model::{Protocol, Reach};
    use pretty_assertions::assert_eq;

    use super::*;

    const DOCKER: &str = r#"/jellyfin|jellyfin/jellyfin:10.10.3|sha256:aa|true|{"7359/udp":[{"HostIp":"0.0.0.0","HostPort":"7359"},{"HostIp":"::","HostPort":"7359"}],"8096/tcp":[{"HostIp":"127.0.0.1","HostPort":"8096"}],"8920/tcp":null}
/db|localhost:5000/postgres|sha256:bb|false|{}
/built|sha256:cc|sha256:cc|false|null
/watchtower|containrrr/watchtower:latest|sha256:dd|true|{}"#;

    fn sources(section: &str, body: &str) -> Vec<Source<Container>> {
      let text = format!("@@ on Linux\n@@ {section}\n {}\n@@ end\n", body.replace('\n', "\n "));
      let text = text.replace("\n !", "\n!").replace("\n @@", "\n@@");
      super::super::parse(&Frame::parse(&text).unwrap())
    }

    #[test]
    fn it_fails_the_whole_list_of_an_engine_for_one_bad_row() {
      let failed = Part::Failed("Mako cannot read the list of containers".into());
      for body in [
        format!("{DOCKER}\n/cut|nginx:1.27|sha256:ee"),
        format!("/odd|nginx:1.27|sha256:ee|true|[]\n{DOCKER}"),
        "warning: no such field".to_owned(),
      ] {
        let body = format!("{body}\n0\n@@ podman\nweb|nginx:1.27|0a1b|true|null\n0");
        let sources = sources("docker", &body);
        assert_eq!(sources[0].items(), &failed, "{body}");
        assert_eq!(sources[1].items().read().map(Vec::len), Some(1));
      }
      assert_eq!(sources("docker", "\n0")[0].items(), &Part::Missing);
    }

    #[test]
    fn it_reads_docker() {
      let sources = sources("docker", &format!("{DOCKER}\n0"));
      let named = |name: &str| Container::default().with_name(name.into());
      let port = |number, protocol, reach| Port::new(number, protocol, reach);
      assert_eq!(sources[1].items(), &Part::Missing);
      assert_eq!(
        sources[0].items().read().unwrap(),
        &[
          named("built").with_digest(Some("sha256:cc".into())),
          named("db")
            .with_digest(Some("sha256:bb".into()))
            .with_image(Some("localhost:5000/postgres".into())),
          named("jellyfin")
            .with_image(Some("jellyfin/jellyfin".into()))
            .with_is_running(true)
            .with_ports(vec![
              port(7359, Protocol::Udp, Reach::Any),
              port(8096, Protocol::Tcp, Reach::Local),
            ])
            .with_version(Some("10.10.3".into())),
          named("watchtower")
            .with_digest(Some("sha256:dd".into()))
            .with_image(Some("containrrr/watchtower".into()))
            .with_is_running(true)
            .with_version(Some("latest".into())),
        ]
      );
    }

    #[test]
    fn it_reads_podman() {
      let body = "web|docker.io/library/nginx:1.27|0a1b|true|{\"80/tcp\":[{\"HostIp\":\"\",\"HostPort\":\"8080\"}]}\n0";
      let sources = sources("podman", body);
      let containers = sources[1].items().read().unwrap();
      assert_eq!(containers[0].image().as_deref(), Some("docker.io/library/nginx"));
      assert_eq!(containers[0].digest(), &None);
      assert_eq!(containers[0].ports(), &[Port::new(8080, Protocol::Tcp, Reach::Any)]);
    }

    #[test]
    fn it_tells_no_access_from_a_failure() {
      let complaint = "permission denied while trying to connect to the docker API at unix:///var/run/docker.sock";
      let denied = sources("docker", &format!("\n1\n!{complaint}"));
      assert_eq!(denied[0].items(), &Part::NoAccess(complaint.into()));
      let stopped = sources("docker", "\n1\n!Cannot connect to the Docker daemon");
      assert!(matches!(stopped[0].items(), Part::Failed(_)));
      let slow = sources("docker", "\n143");
      assert_eq!(slow[0].items(), &Part::Failed("it did not answer in time".into()));
    }
  }
}
