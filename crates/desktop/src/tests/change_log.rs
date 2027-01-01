//! The change log on the page of a host.

use std::fmt::Write;

use jiff::{Timestamp, ZonedDateTime};
use mako_monitor::{Docs, Fetched, HostDocs};
use pretty_assertions::assert_eq;

use super::{notes::Lab, *};

const DAY: i64 = 24 * HOUR;
const HOUR: i64 = 60 * 60 * 1000;

/// Writes a log as the file has it.
struct File(String);

impl File {
  fn new() -> Self {
    Self("# Change log of box\n\n<!-- mako log 1 -->\n\nAll times are in UTC.\n".into())
  }

  fn day(&mut self, at: i64) -> &mut Self {
    write!(self.0, "\n## {}\n", time(at).strftime("%Y-%m-%d")).unwrap();
    self
  }

  /// An entry of Mako with these changes, and these to software that nobody chose.
  fn found(&mut self, id: &str, from: i64, to: i64, lines: &[&str], others: &[String]) -> &mut Self {
    self.head("Between then and now", id, from, to);
    for line in lines {
      self.line(line);
    }
    if !others.is_empty() {
      let intro = if lines.is_empty() {
        format!("{} packages that nobody chose:", others.len())
      } else {
        format!("And {} other packages:", others.len())
      };
      write!(self.0, "\n{intro}\n\n").unwrap();
      for line in others {
        self.line(line);
      }
    }
    self
  }

  fn head(&mut self, heading: &str, id: &str, from: i64, to: i64) -> &mut Self {
    let stamp = |at| time(at).strftime("%Y-%m-%dT%H:%M:%SZ");
    write!(
      self.0,
      "\n### {heading}\n\n<!-- mako {id} {} {} -->\n\n",
      stamp(from),
      stamp(to)
    )
    .unwrap();
    self
  }

  fn line(&mut self, line: &str) {
    let (sign, text) = line.split_once(' ').unwrap();
    writeln!(self.0, "- `{sign}` {text}").unwrap();
  }

  fn text(&mut self, text: &str) -> &mut Self {
    write!(self.0, "\n{text}\n").unwrap();
    self
  }
}

pub(super) fn lab(width: f32, log: &str) -> Lab {
  let mut lab = Lab::with_file(width, Some(("log.md", log)));
  lab.stage.press(&["3"]);
  lab.stage.wait("the log shows", |stage| stage.shows("log-count"));
  lab
}

/// Each kind of entry and each kind of change.
pub(super) fn sample() -> String {
  let noon = noon();
  let mut file = File::new();
  file.day(noon);
  file.found(
    "a1b2-9",
    noon - HOUR,
    noon,
    &[
      "~ Updated docker-ce 27.3.1 → 27.4.0 (apt)",
      "+ Installed tailscale 1.78.1 (apt)",
      "~ Container jellyfin runs another image: jellyfin/jellyfin:10.10.2 → jellyfin/jellyfin:10.10.3",
      "+ Port opened: 41641/udp, by tailscaled",
      "− Port closed: 9443/tcp, was portainer",
      "~ Kernel: 6.12.5-amd64 → 6.12.6-amd64",
    ],
    &[],
  );
  file.text("> Comment: I did this by hand.\n> It took a while.");
  file.found(
    "a1b2-8",
    noon - 3 * HOUR,
    noon - 2 * HOUR,
    &["~ Updated curl 8.11.0 → 8.11.1 (apt)"],
    &packages(212),
  );
  let day = noon - DAY;
  let mut others = packages(36);
  others.push("+ Installed linux-image-6.12.6-amd64 6.12.6-1 (apt)".into());
  others.push("~ Updated intel-media-va-driver 24.3.3 → 24.4.4 (apt)".into());
  file.day(day).found("a1b2-7", day - HOUR, day, &[], &others);
  file.text("### You wrote\n\n<!-- mako you-000001 -->\n\nNew router.\nThe range moved.");
  let day = noon - 10 * DAY;
  file.day(day);
  file.found(
    "m1b2-6",
    day - 7 * DAY,
    day,
    &["+ Disk came: Seagate ST8000DM004 8 TB"],
    &[],
  );
  file.text("Swapped the power supply for a Corsair SF450.");
  file.head(
    "Containers are known from here",
    "a1b2-5",
    day - 2 * HOUR,
    day - 2 * HOUR,
  );
  let day = noon - 800 * DAY;
  file.day(day).head("The log starts here", "a1b2-1", day, day);
  file.0
}

fn count(lab: &mut Lab) -> String {
  lab.stage.label("log-count").unwrap()
}

/// Noon today, so that an hour before or after it is the same day.
fn noon() -> i64 {
  let now = ZonedDateTime::now();
  let noon = now.date().at(12, 0, 0, 0).to_zoned_datetime(now.time_zone().clone());
  noon.unwrap().timestamp().as_millisecond()
}

fn packages(count: usize) -> Vec<String> {
  (0..count)
    .map(|index| format!("~ Updated lib{index:03} 1.0 → 1.1 (apt)"))
    .collect()
}

fn time(at: i64) -> Timestamp {
  Timestamp::from_millisecond(at).unwrap()
}

fn type_in(lab: &mut Lab, key: &str, words: &str) {
  // Without a field to leave, this would leave the page.
  if lab.stage.is_typing() {
    lab.stage.press(&["escape"]);
  }
  lab.stage.press(&[key]);
  lab.stage.write(words);
}

#[test]
fn it_finds_words_and_kinds() {
  let mut lab = lab(1200.0, &sample());
  type_in(&mut lab, "/", "LIB211");
  assert_eq!(count(&mut lab), "1 change in 1 entry, from the whole log");
  // The hit is in a fold that was closed.
  assert!(lab.stage.shows("log line a1b2-8 other 0"));
  lab.stage.save("log-search");
  type_in(&mut lab, "/", "by hand");
  assert_eq!(count(&mut lab), "1 change in 1 entry, from the whole log");
  assert!(lab.stage.shows("log line a1b2-9 0"));
  type_in(&mut lab, "/", "corsair");
  assert_eq!(count(&mut lab), "1 change in 1 entry, from the whole log");
  type_in(&mut lab, "/", "zzzz");
  assert_eq!(count(&mut lab), "No change in this log has \"zzzz\" in it.");
  lab.stage.press(&["escape"]);
  lab.stage.click("log-Ports");
  assert_eq!(count(&mut lab), "2 changes in 1 entry, from the whole log");
  lab.stage.click("log-Yours");
  assert_eq!(count(&mut lab), "2 changes in 2 entries, from the whole log");
  lab.stage.click("log-Containers");
  assert_eq!(count(&mut lab), "1 change in 1 entry, from the whole log");
}

#[test]
fn it_fits_a_narrow_window() {
  let mut lab = lab(560.0, &sample());
  let bounds = lab.stage.find("log a1b2-9".into()).unwrap().bounds();
  assert!(bounds.right() <= px(560.0));
  lab.stage.turn_theme(Mode::Light);
  lab.stage.save("log-narrow");
}

#[test]
fn it_goes_only_to_a_day_with_an_entry_that_shows() {
  let days_ago = |days: i64| time(noon() - days * DAY).strftime("%-d %b %Y").to_string();
  let all = if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" };
  let current = |lab: &mut Lab| lab.stage.read(|mako| mako.docs.current_change());
  let mut searched = lab(1200.0, &sample());
  type_in(&mut searched, "/", "seagate");
  searched.stage.press(&["tab"]);
  let mut picked = lab(1200.0, &sample());
  picked.stage.click("log-Facts");
  picked.stage.press(&["g"]);
  for lab in [&mut searched, &mut picked] {
    // The nearest one before that day, and the oldest one when there is none.
    for days in [1, 20] {
      lab.stage.press(&[all]);
      lab.stage.write(&days_ago(0));
      lab.stage.press(&[all]);
      lab.stage.write(&days_ago(days));
      assert_eq!(current(lab).as_deref(), Some("m1b2-6"), "{days}");
      assert!(lab.stage.shows("log m1b2-6"));
    }
  }
  type_in(&mut searched, "/", "zzzz");
  let before = current(&mut searched);
  searched.stage.press(&["tab", all]);
  searched.stage.write(&days_ago(0));
  assert_eq!(current(&mut searched), before);
  assert_eq!(count(&mut searched), "No change in this log has \"zzzz\" in it.");
}

#[test]
fn it_keeps_the_page_still_when_an_entry_comes() {
  let mut lab = lab(1200.0, &sample());
  let noon = noon();
  let new = File::new()
    .day(noon)
    .found("a1b2-10", noon, noon + HOUR, &["+ Installed htop 3.3.0 (apt)"], &[])
    .0
    .clone();
  let old = sample();
  let old = &old[old.find("\n### ").unwrap()..];
  lab.write_log(&format!("{new}{old}"));
  lab.stage.wait("the button", |stage| stage.shows("log-news"));
  assert!(!lab.stage.shows("log a1b2-10"));
  assert_eq!(lab.stage.label("log-news").unwrap(), "1 new entry. Show it");
  lab.stage.save("log-news");
  lab.stage.click("log-news");
  assert!(lab.stage.shows("log a1b2-10") && !lab.stage.shows("log-news"));
}

#[test]
fn it_moves_by_entry_and_by_day() {
  let mut lab = lab(1200.0, &sample());
  let current = |lab: &mut Lab| lab.stage.read(|mako| mako.docs.current_change());
  lab.stage.press(&["down"]);
  assert_eq!(current(&mut lab).as_deref(), Some("a1b2-9"));
  lab.stage.press(&["j"]);
  assert_eq!(current(&mut lab).as_deref(), Some("a1b2-8"));
  lab.stage.press(&["enter"]);
  assert!(lab.stage.shows("log line a1b2-8 other 0"));
  lab.stage.press(&["enter"]);
  assert!(!lab.stage.shows("log line a1b2-8 other 0"));
  lab.stage.press(&["k", "up"]);
  let day = time(noon() - 9 * DAY).strftime("%-d %b %Y").to_string();
  type_in(&mut lab, "g", &day);
  assert_eq!(current(&mut lab).as_deref(), Some("m1b2-6"));
  assert!(lab.stage.shows("log m1b2-6"));
  lab.stage.save("log-day");
}

#[test]
fn it_offers_only_new_entries_that_show() {
  let noon = noon();
  let old = sample();
  let old = &old[old.find("\n### ").unwrap()..];
  // The new entries with these numbers and changes, above the old ones.
  let with = |new: &[(u32, &str)]| {
    let mut file = File::new();
    file.day(noon);
    for (number, line) in new {
      file.found(&format!("a1b2-{number}"), noon, noon + HOUR, &[line], &[]);
    }
    format!("{}{old}", file.0)
  };
  let (htop, kernel) = (
    (11, "+ Installed htop 3.3.0 (apt)"),
    (10, "~ Kernel: 6.12.6-amd64 → 6.12.7-amd64"),
  );
  for is_kind in [false, true] {
    let mut lab = lab(1200.0, &sample());
    if is_kind {
      lab.stage.click("log-Facts");
    } else {
      type_in(&mut lab, "/", "kernel:");
    }
    lab.write_log(&with(&[htop, kernel]));
    lab.stage.wait("the button", |stage| stage.shows("log-news"));
    assert_eq!(lab.stage.label("log-news").unwrap(), "1 new entry. Show it");
    lab.stage.click("log-news");
    let current = lab.stage.read(|mako| mako.docs.current_change());
    assert_eq!(current.as_deref(), Some("a1b2-10"));
    assert!(lab.stage.shows("log a1b2-10") && !lab.stage.shows("log a1b2-11"));
    // One that does not fit joins the log. Another line of the file tells when Mako read it.
    let before = count(&mut lab);
    let new = with(&[(12, "+ Installed mtr 0.95 (apt)"), htop, kernel]);
    lab.write_log(&new.replace("Kernel: 6.12.5-amd64", "Updated kernel 6.12.5-amd64"));
    lab.stage.wait("the new log", |stage| {
      stage.shows("log-news") || stage.label("log-count").unwrap() != before
    });
    assert!(!lab.stage.shows("log-news"));
    if is_kind {
      lab.stage.click("log-All");
    } else {
      lab.stage.press(&["/", "escape"]);
    }
    // The first key goes back to the entry from before.
    lab.stage.press(&["k", "k", "k"]);
    let current = lab.stage.read(|mako| mako.docs.current_change());
    assert_eq!(current.as_deref(), Some("a1b2-12"));
  }
  // A search that starts later takes the button away.
  let mut lab = lab(1200.0, &sample());
  lab.write_log(&with(&[htop]));
  lab.stage.wait("the button", |stage| stage.shows("log-news"));
  type_in(&mut lab, "/", "curl");
  assert!(!lab.stage.shows("log-news"));
}

#[test]
fn it_opens_a_very_long_log() {
  let mut file = File::new();
  let noon = noon();
  for index in 0..12_000_i64 {
    let at = noon - index * 2 * HOUR;
    if index % 12 == 0 {
      file.day(at);
    }
    file.found(
      &format!("a1b2-{}", 20_000 - index),
      at - HOUR,
      at,
      &["~ Updated curl 1 → 2 (apt)"],
      &packages(8),
    );
  }
  let mut lab = Lab::with_file(1200.0, Some(("log.md", &file.0)));
  let start = std::time::Instant::now();
  lab.stage.press(&["3"]);
  lab.stage.wait("the log shows", |stage| stage.shows("log a1b2-20000"));
  println!("a log of 108,000 changes opened in {:?}", start.elapsed());
  let start = std::time::Instant::now();
  type_in(&mut lab, "/", "curl");
  assert_eq!(count(&mut lab), "12,000 changes in 12,000 entries, from the whole log");
  println!("a search took {:?}", start.elapsed());
  lab.stage.press(&["escape", "end"]);
  assert!(lab.stage.shows("log-older"));
}

#[test]
fn it_says_how_the_log_is() {
  let mut lab = Lab::new(1200.0, None);
  lab.stage.press(&["3"]);
  lab.stage.wait("an empty log", |stage| stage.shows("log-empty"));
  lab.stage.save("log-empty");
  let show = |lab: &mut Lab, docs: HostDocs| {
    let mako = lab.stage.mako.clone();
    lab.stage.cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        mako.docs_folder.now = Docs {
          hosts: [("box".to_owned(), docs)].into(),
          ..Docs::default()
        };
        cx.notify();
      });
    });
    lab.stage.draw();
  };
  let fetched = Fetched {
    entries: 640,
    from: noon() - 400 * DAY,
    is_done: false,
    to: noon() - 300 * DAY,
  };
  show(
    &mut lab,
    HostDocs {
      fetched: Some(fetched),
      ..HostDocs::default()
    },
  );
  let said = lab.stage.label("log-progress").unwrap();
  assert!(
    said.starts_with("Getting the log from the agent of box: up to "),
    "{said}"
  );
  assert!(said.contains(" so far, 640 entries. "), "{said}");
  let docs = HostDocs {
    fetched: Some(Fetched {
      is_done: true,
      ..fetched
    }),
    problem: Some(mako_docs::Problem::ReadOnly),
    ..HostDocs::default()
  };
  show(&mut lab, docs);
  assert!(
    lab
      .stage
      .label("log-progress")
      .unwrap()
      .starts_with("Got 640 entries from the agent of box, back to ")
  );
  let unwritten = lab.stage.label("log-unwritten").unwrap();
  assert!(
    unwritten.starts_with("Mako cannot write the change log of box. The file may not be written."),
    "{unwritten}"
  );
  lab.stage.save("log-unwritten");
  let failed = |fetched| HostDocs {
    agent_failure: Some("permission denied".into()),
    fetched,
    ..HostDocs::default()
  };
  show(&mut lab, failed(None));
  let missing = lab.stage.label("log-missing").unwrap();
  assert!(
    missing.starts_with(
      "Entries may be missing from the log of box. Its agent cannot read its own change log: permission denied. What \
       Mako got before shows below."
    ),
    "{missing}"
  );
  show(&mut lab, failed(Some(fetched)));
  let missing = lab.stage.label("log-missing").unwrap();
  assert!(
    missing.contains("Its agent stopped part way through its own change log: permission denied. Entries up to "),
    "{missing}"
  );
  lab.stage.save("log-missing");
  show(&mut lab, HostDocs::default());
  assert!(!lab.stage.shows("log-missing"));
  lab.write_log("no log");
  lab.stage.wait("the question", |stage| stage.shows("log-problem"));
  let question = lab.stage.label("log-problem").unwrap();
  assert!(
    question.starts_with("Docs named box are in the folder already."),
    "{question}"
  );
  lab
    .stage
    .monitor
    .answer_docs(&["box".into()], mako_docs::Answer::Use)
    .unwrap();
  lab.stage.wait("the problem", |stage| {
    stage
      .label("log-problem")
      .is_some_and(|problem| problem.starts_with("Mako cannot read"))
  });
  let problem = lab.stage.label("log-problem").unwrap();
  assert!(
    problem.starts_with("Mako cannot read the change log of box. log.md is not text"),
    "{problem}"
  );
  lab.stage.save("log-problem");
  lab.use_folder(false);
  assert!(lab.stage.shows("docs-first-use"));
}

#[test]
fn it_shows_each_kind_of_entry() {
  let mut lab = lab(1200.0, &sample());
  let said = count(&mut lab);
  assert!(said.starts_with("4 entries since "), "{said}");
  assert!(said.ends_with(". Mako looks only while it is open."), "{said}");
  let first = lab.stage.label("log a1b2-9").unwrap();
  assert_eq!(first, "Today, In the hour before 12:00, 6 changes");
  assert!(lab.stage.shows("log day Today") && lab.stage.shows("log day Yesterday"));
  assert!(!lab.stage.shows("log line a1b2-8 other 0"));
  lab.stage.turn_theme(Mode::Dark);
  lab.stage.save("log-dark");
  lab.stage.click("log fold a1b2-8");
  assert!(lab.stage.shows("log line a1b2-8 other 0"));
  assert_eq!(lab.stage.label("log more a1b2-8").unwrap(), "Show 50 more of 212");
  lab.stage.press(&["pagedown"]);
  lab.stage.click("log more a1b2-8");
  assert_eq!(lab.stage.read(|mako| mako.docs.open_changes("a1b2-8")), Some(100));
  lab.stage.press(&["/", "escape", "end"]);
  lab.stage.save("log-end");
  let mark = lab.stage.label("log a1b2-1").unwrap();
  assert!(
    mark.starts_with("The log starts here, on ") && mark.ends_with("Nothing before it is known."),
    "{mark}"
  );
  let known = lab.stage.label("log a1b2-5").unwrap();
  assert!(known.starts_with("Containers are known from "), "{known}");
  let far = lab.stage.label("log m1b2-6").unwrap();
  assert!(far.ends_with(", 7 days apart, 1 change"), "{far}");
  assert!(
    lab
      .stage
      .label("log typed 1")
      .unwrap()
      .contains("Typed into the file, not by Mako")
  );
  let yours = lab.stage.label("log you-000001").unwrap();
  assert_eq!(yours, "Your entry of Yesterday: New router.");
}
