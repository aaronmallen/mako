//! The notes on the page of a host.

use pretty_assertions::assert_eq;

use super::*;
use crate::screens::docs_folder::Pick;

const DIAGRAM: &str = "```mermaid\nflowchart LR\nA --> B\n```\n";
/// A diagram of each kind that Mako draws, with long words, groups and notes.
const KINDS: [&str; 5] = [
  "flowchart LR\nsubgraph lab [Everything in the rack]\nA[Wide words with WWWW] -->|a label on a line| \
   B{Is it up?}\nend\nB --> C([Mako])",
  "sequenceDiagram\nparticipant A as Workstation in the office\nA->>+B: Asks for the newest readings\nNote over A,B: \
   Only while the host shows\nloop Every second\nB-->>-A: Answers with WWWW\nend\ncritical \
   Write it down\nB->>B: Save\nend",
  "stateDiagram-v2\n[*] --> Waiting\nWaiting --> Running: the host answers\nstate Running {\n[*] --> \
   ReadsTheSensors\n}\nRunning --> [*]",
  "classDiagram\nclass HomeServerWithManyDisksAndTwoPowerSuppliesAtTheBottomOfTheRack {\n+String name\n+readTemperatures() List\n}\nRouter <|-- \
   HomeServerWithManyDisksAndTwoPowerSuppliesAtTheBottomOfTheRack : is a",
  "erDiagram\nWORKSTATION ||--o{ BACKUP_SNAPSHOT : writes\nBACKUP_SNAPSHOT {\nstring location_of_the_copy\nint \
   size\n}",
];
const NOTES: &str = "\
# What this host is for

Serves video to the house. **Do not reboot it on Friday evenings.** Its config is in `/etc/jellyfin`.

See the [Jellyfin docs](https://jellyfin.org/docs/) or [the old notes](file:///home/me/old.txt).

- [x] Tested a restore in November
- [ ] Write down the BIOS settings
- Docker stacks: `/opt/stacks`

```
docker run -d --name jellyfin --device /dev/dri/renderD128 -v /opt/stacks/jellyfin/config:/config -v /media:/media:ro
systemctl restart jellyfin
```

| What | Where | When | Kept for |
| --- | --- | --- | --- |
| /etc and /opt/stacks | backup-box:/backup/media-box | nightly at 03:10 | 30 days |

> The media can be ripped again. The config cannot.

![The rack](diagrams/rack.png)

---

1. Install Debian 13
2. Start the stacks
";

/// A Mako with a docs folder, open at the docs of a host that is offline.
pub(super) struct Lab {
  pub docs: tempfile::TempDir,
  pub stage: Stage,
}

impl Lab {
  pub fn new(width: f32, notes: Option<&str>) -> Self {
    Self::with_file(width, notes.map(|notes| ("notes.md", notes)))
  }

  /// Has this file in the folder of the host from the start.
  pub fn with_file(width: f32, file: Option<(&str, &str)>) -> Self {
    let docs = tempfile::tempdir().unwrap();
    let host = Host::new("box", "127.0.0.1:1", SourceType::Ssh).unwrap();
    let stage = Stage::with_size(width, 1500.0, Vec::new());
    stage.cx.allow_parking();
    stage.monitor.add_host(host, "").unwrap();
    let mut lab = Self {
      docs,
      stage,
    };
    if let Some((name, text)) = file {
      lab.write(name, text);
    }
    lab.use_folder(true);
    lab.stage.open(Screen::Host("box".into()));
    lab.stage.press(&["d"]);
    if file.is_some() {
      // The folder was not put there by this Mako, so it asks first.
      lab.stage.wait("the question", |stage| {
        stage
          .monitor
          .docs()
          .hosts
          .get("box")
          .is_some_and(|docs| docs.question.is_some())
      });
      lab
        .stage
        .monitor
        .answer_docs(&["box".into()], mako_docs::Answer::Use)
        .unwrap();
    }
    lab
  }

  /// Waits until this button has the keyboard.
  pub fn has_keyboard(&mut self, id: &'static str) {
    self.stage.wait(id, |stage| {
      stage.find(id.into()).and_then(|button| button.focused()) == Some(true)
    });
  }

  pub fn log(&self) -> String {
    std::fs::read_to_string(self.docs.path().join("box/log.md")).unwrap_or_default()
  }

  pub fn use_folder(&mut self, uses: bool) {
    let folder = uses.then(|| self.docs.path().to_owned());
    let mako = self.stage.mako.clone();
    self
      .stage
      .monitor
      .update_settings(|settings| settings.with_docs(folder))
      .unwrap();
    self.stage.cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        mako.settings = mako.monitor.settings();
        mako.refresh(cx);
      });
    });
    self.stage.draw();
  }

  pub fn write_log(&self, text: &str) {
    self.write("log.md", text);
  }

  fn ask(&mut self) -> String {
    self.stage.wait("Mako asks", |stage| stage.shows("notes-ask"));
    self.stage.label("notes-ask").unwrap()
  }

  fn file(&self) -> String {
    std::fs::read_to_string(self.docs.path().join("box/notes.md")).unwrap_or_default()
  }

  fn files(&self) -> Vec<String> {
    let files = std::fs::read_dir(self.docs.path().join("box")).unwrap().flatten();
    files.map(|file| file.file_name().into_string().unwrap()).collect()
  }

  /// Starts a look at the notes as the file has them now, and returns what brings its answer.
  fn hold_look(&mut self) -> impl FnOnce(&mut Self) + use<> {
    let mako = self.stage.mako.clone();
    let answer = self
      .stage
      .cx
      .update(|cx| mako.update(cx, |mako, cx| mako.hold_look(cx)));
    move |lab| {
      lab.stage.cx.update(|cx| mako.update(cx, answer));
    }
  }

  fn is_editing(&mut self) -> bool {
    self.stage.read(|mako| mako.docs.is_editing())
  }

  /// The notes as Mako has them.
  fn seen(&mut self) -> String {
    self.stage.read(|mako| mako.docs.notes_seen()).unwrap()
  }

  fn start(&mut self, button: &'static str) {
    self.stage.wait(button, |stage| stage.shows(button));
    self.stage.press(&["e"]);
    assert!(self.is_editing());
  }

  fn status(&mut self, words: &str) {
    self.stage.wait(words, |stage| {
      stage
        .label("notes-status")
        .is_some_and(|status| status.starts_with(words))
    });
  }

  fn text(&mut self) -> String {
    let field = self.stage.read(|mako| mako.docs.notes_field()).unwrap();
    self.stage.cx.update(|cx| field.read(cx).value().to_string())
  }

  fn write(&self, name: &str, text: &str) {
    let folder = self.docs.path().join("box");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(name), text).unwrap();
  }

  fn write_file(&self, text: &str) {
    self.write("notes.md", text);
  }
}

#[test]
fn it_asks_before_text_is_lost() {
  let mut lab = Lab::new(1200.0, Some("Mine\n"));
  for (key, screen) in [
    ("s", Screen::Servers),
    ("m", Screen::Overview),
    ("d", Screen::Host("box".into())),
  ] {
    lab.start("edit-notes");
    lab.stage.write("New ");
    lab.stage.press(&["escape", key]);
    let asked = lab.ask();
    assert!(
      asked.starts_with("The notes of box have changes that are not saved"),
      "{asked}"
    );
    lab.stage.click("notes-go-on");
    assert!(lab.is_editing() && lab.text().contains("New "));
    lab.stage.press(&["escape", key]);
    lab.ask();
    lab.stage.click("notes-discard");
    assert_eq!(lab.stage.read(|mako| mako.screen.clone()), screen);
    assert_eq!(lab.file(), "Mine\n");
    lab.stage.open(Screen::Host("box".into()));
    if !lab.stage.read(|mako| mako.docs.is_open()) {
      lab.stage.press(&["d"]);
    }
  }
  lab.start("edit-notes");
  lab.stage.write("Kept ");
  lab.stage.press(&["escape", "2"]);
  lab.ask();
  lab.stage.save("notes-leave");
  lab.stage.click("notes-save-first");
  lab
    .stage
    .wait("the software shows", |stage| stage.read(|mako| !mako.docs.is_editing()));
  assert_eq!(lab.file(), "Kept Mine\n");
  assert!(lab.stage.read(|mako| mako.docs.is_long()));
}

#[test]
fn it_asks_before_text_is_lost_on_each_way_out_of_the_app() {
  let mut lab = Lab::new(1200.0, Some("Mine\n"));
  lab.start("edit-notes");
  lab.stage.write("New ");
  lab.stage.press(&["escape"]);
  let before = lab.stage.gone();
  for way in ["system close", "close button", "Quit", "restart", "import"] {
    lab.stage.leave_app(way);
    let asked = lab.ask();
    assert!(
      asked.starts_with("The notes of box have changes that are not saved"),
      "{asked}"
    );
    assert_eq!(lab.stage.gone(), before, "{way}");
    lab.stage.click("notes-go-on");
    assert_eq!(
      (lab.text().as_str(), lab.file().as_str()),
      ("New Mine\n", "Mine\n"),
      "{way}"
    );
  }
  lab.stage.leave_app("restart");
  // The save waits until the next `draw`, and the restart waits for the save.
  lab.stage.press_only("notes-save-first");
  assert_eq!(lab.stage.gone(), before);
  lab
    .stage
    .wait("the restart", |stage| stage.gone().last() == Some(&"restart"));
  assert_eq!(lab.file(), "New Mine\n");
}

#[test]
fn it_asks_for_a_folder_and_keeps_the_text_of_a_failed_save() {
  let mut lab = Lab::new(1200.0, Some("One\n"));
  lab.use_folder(false);
  assert!(lab.stage.shows("docs-first-use"));
  lab.stage.save("notes-no-folder");
  lab.stage.click("docs-first-pick");
  assert!(lab.stage.shows("docs-waiting"));
  let (mako, folder) = (lab.stage.mako.clone(), lab.docs.path().to_owned());
  lab
    .stage
    .cx
    .update_window(lab.stage.window, |_, window, cx| {
      mako.update(cx, |mako, cx| mako.take_pick(Pick::Folder(folder), window, cx));
    })
    .unwrap();
  lab.start("edit-notes");
  lab.stage.write("Mine ");
  let away = lab.docs.path().with_extension("away");
  std::fs::rename(lab.docs.path(), &away).unwrap();
  lab.stage.click("save-notes");
  let asked = lab.ask();
  assert!(
    asked.starts_with("The notes were not saved: Mako cannot find the docs folder."),
    "{asked}"
  );
  lab.stage.save("notes-failed");
  std::fs::rename(&away, lab.docs.path()).unwrap();
  lab.stage.click("notes-again");
  lab.status("Saved at ");
  assert_eq!(lab.file(), "Mine One\n");
}

#[test]
fn it_changes_the_diagram_font_size_and_colors_while_open() {
  let mut lab = Lab::new(
    1200.,
    Some("```mermaid\nsequenceDiagram\nparticipant A as Wide actor name here\nA->>B: hello\n```"),
  );
  lab.stage.wait("picture", |s| s.shows("notes 0"));
  lab.stage.click("notes 0");
  let picture = |s: &mut Stage| s.read(|m| m.docs.notes.drawings.full.as_ref().unwrap().drawing.clone());
  let mut previous = picture(&mut lab.stage);
  let mut widths = Vec::new();
  let mako = lab.stage.mako.clone();
  for name in [TEXT_FONT, WIDE_FONT] {
    for scale in [0.85, 1.5] {
      lab.stage.cx.update(|cx| {
        mako.update(cx, |m, cx| {
          m.fonts.name = Some(name.into());
          m.palette.face.custom = name != TEXT_FONT;
          m.text_scale = scale;
          cx.notify();
        })
      });
      lab
        .stage
        .wait("new layout", |s| !std::sync::Arc::ptr_eq(&picture(s), &previous));
      previous = picture(&mut lab.stage);
      widths.push(previous.size.width);
    }
  }
  assert!(
    widths[1] > widths[0] && widths[3] > widths[2] && widths[2] > widths[0],
    "{widths:?}"
  );
  let color = gpui_kit::rgb(0x345678);
  lab.stage.cx.update(|cx| {
    mako.update(cx, |m, cx| {
      m.palette.ground = color;
      cx.notify();
    })
  });
  lab.stage.wait("theme", |s| picture(s).ground == color);
  assert!(lab.stage.read(|m| std::sync::Arc::ptr_eq(
    &m.docs.notes.drawings.full.as_ref().unwrap().drawing,
    m.docs.notes.drawings.get(0).unwrap().as_ref().unwrap()
  )));
  lab.stage.press(&["escape", "enter"]);
  assert!(lab.stage.shows("diagram-view"));
}

#[test]
fn it_closes_a_diagram_before_showing_a_save_problem() {
  for conflict in [true, false] {
    let mut lab = Lab::new(1200., Some(DIAGRAM));
    lab.start("edit-notes");
    lab.stage.write(" ");
    let draft = lab.text();
    lab.stage.click("Preview");
    lab.stage.wait("preview", |s| s.shows("preview 0"));
    lab.stage.click("preview 0");
    let mako = lab.stage.mako.clone();
    lab
      .stage
      .cx
      .update_window(lab.stage.window, |_, window, cx| {
        mako.update(cx, |this, cx| this.fail_save(conflict, window, cx));
      })
      .unwrap();
    lab.ask();
    assert!(!lab.stage.shows("diagram-view"));
    lab.stage.press(&["enter"]);
    assert!(!lab.stage.shows("notes-ask"));
    assert_eq!(lab.text(), draft);
  }
}

#[test]
fn it_draws_diagrams_after_either_answer_to_a_conflict() {
  for mine in [false, true] {
    let mut lab = Lab::new(1200., Some(DIAGRAM));
    lab.start("edit-notes");
    lab.stage.write(" ");
    lab.write_file(&DIAGRAM.replace("A --> B", "B --> C"));
    lab.stage.click("save-notes");
    lab.ask();
    lab.stage.click(if mine { "notes-mine" } else { "notes-theirs" });
    if mine {
      lab.status("Saved at ");
      lab.stage.click("cancel-notes");
    }
    lab.stage.wait("a diagram", |s| {
      s.label("notes 0").as_deref() == Some("Flowchart. Open at full size")
    });
  }
}

#[test]
fn it_draws_diagrams_in_notes_preview_and_after_a_save() {
  let mut lab = Lab::new(560., Some(DIAGRAM));
  lab.stage.wait("notes diagram", |s| {
    s.label("notes 0").as_deref() == Some("Flowchart. Open at full size")
  });
  lab.stage.click("notes 0 copy");
  assert!(!lab.stage.shows("diagram-view"));
  assert_eq!(
    lab
      .stage
      .cx
      .update(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
      .unwrap(),
    "flowchart LR\nA --> B"
  );
  lab.start("edit-notes");
  lab.stage.write(" ");
  lab.stage.click("Preview");
  lab.stage.wait("preview diagram", |s| {
    s.label("preview 0").as_deref() == Some("Flowchart. Open at full size")
  });
  lab.stage.click("save-notes");
  lab.status("Saved at ");
  lab.stage.click("cancel-notes");
  lab.stage.wait("saved diagram", |s| {
    s.label("notes 0").as_deref() == Some("Flowchart. Open at full size")
  });
  lab.write_file("Before\n\n```mermaid\nbad\n```\n\nAfter");
  lab.stage.wait("source and neighbours", |s| {
    s.shows("notes 0") && s.label("notes 1").as_deref() == Some("bad") && s.shows("notes 2")
  });
  lab.write_file(DIAGRAM);
  lab.stage.wait("repaired diagram", |s| {
    s.label("notes 0").as_deref() == Some("Flowchart. Open at full size")
  });
}

#[test]
fn it_drops_a_look_from_before_a_save_ended() {
  // The answer comes after the save, or while it runs.
  for comes_late in [true, false] {
    let mut lab = Lab::new(1200.0, Some("One\n"));
    lab.start("edit-notes");
    lab.stage.write("Mine ");
    if comes_late {
      let answer = lab.hold_look();
      lab.stage.click("save-notes");
      lab.status("Saved at ");
      answer(&mut lab);
    } else {
      // The save waits until the next `draw`, so this stands for what it writes before its end.
      lab.stage.press_only("save-notes");
      lab.write_file("Mine One\n");
      let answer = lab.hold_look();
      answer(&mut lab);
      lab.write_file("One\n");
      assert_eq!(lab.seen(), "One\n");
      lab.status("Saved at ");
    }
    lab.stage.click("cancel-notes");
    assert_eq!(lab.seen(), "Mine One\n", "{comes_late}");
    assert!(!lab.stage.shows("notes-line"), "{comes_late}");
    // A real change still shows.
    lab.write_file("Theirs\n");
    lab.stage.wait("the new text", |stage| stage.shows("notes-line"));
    assert_eq!(lab.seen(), "Theirs\n");
  }
}

#[test]
fn it_drops_a_look_from_before_the_answer_to_a_clash() {
  for (choice, text) in [("notes-mine", "Mine One\n"), ("notes-theirs", "Theirs\n")] {
    let mut lab = Lab::new(1200.0, Some("One\n"));
    lab.start("edit-notes");
    lab.stage.write("Mine ");
    lab.write_file("Theirs\n");
    lab.stage.click("save-notes");
    lab.ask();
    lab.write_file("One\n");
    let answer = lab.hold_look();
    lab.write_file("Theirs\n");
    lab.stage.click(choice);
    if choice == "notes-mine" {
      lab.status("Saved at ");
    }
    answer(&mut lab);
    if choice == "notes-mine" {
      lab.stage.click("cancel-notes");
    }
    assert_eq!(lab.seen(), text);
  }
}

#[test]
fn it_explains_whole_notes_with_diagrams_in_notes_and_preview() {
  for body in ["x".repeat(500_001), "x".repeat(1_040_000), "> ".repeat(45)] {
    for marked in [true, false] {
      let source = format!("{body}\n{}", if marked { DIAGRAM } else { "```rust\nmermaid\n```" });
      let mut lab = Lab::new(1200., Some(&source));
      lab.stage.wait("whole note", |s| s.shows("notes 0"));
      assert_eq!(lab.stage.shows("notes 0 reason"), marked);
      lab.start("edit-notes");
      lab.stage.click("Preview");
      lab.stage.wait("whole preview", |s| s.shows("preview 0"));
      assert_eq!(lab.stage.shows("preview 0 reason"), marked);
    }
  }
}

#[test]
fn it_fits_markdown_at_both_text_sizes() {
  let mut lab = Lab::new(560.0, Some(NOTES));
  let stage = &mut lab.stage;
  stage.wait("the notes show", |stage| stage.shows("notes 0"));
  for width in [560.0, 1360.0] {
    stage.resize(width, 1700.0);
    for font in [WIDE_FONT, TEXT_FONT] {
      for scale in [0.85, 1.5] {
        stage.fit_text(font, scale);
        let panel = stage.area("panel-notes");
        for id in ["notes 0", "notes 4 copy", "notes 5"] {
          let bounds = stage.area(id);
          assert!(
            bounds.left() >= panel.left() && bounds.right() <= panel.right() && panel.right() <= px(width),
            "{id}: {bounds:?} {panel:?}"
          );
        }
        stage.capture(&format!("notes-{width}-{font}-{scale}"));
        for (key, id) in [("2", "software-top"), ("3", "log-top")] {
          stage.press(&[key]);
          let bounds = stage.area(id);
          assert!(
            bounds.left() >= px(0.0) && bounds.right() <= px(width),
            "{id}: {bounds:?}"
          );
          if key == "2" {
            assert!(stage.area("software-lookup").right() <= bounds.right());
          }
          stage.capture(&format!("{id}-{width}-{font}-{scale}"));
        }
        stage.press(&["1"]);
      }
    }
  }
}

#[test]
fn it_fits_the_words_of_each_diagram_in_its_shapes() {
  let source = KINDS.map(|kind| format!("```mermaid\n{kind}\n```\n")).join("\n");
  let mut lab = Lab::new(1360.0, Some(&source));
  let stage = &mut lab.stage;
  stage.resize(1360.0, 3400.0);
  let mako = stage.mako.clone();
  for font in [WIDE_FONT, TEXT_FONT] {
    stage.cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        mako.fonts.name = Some(font.into());
        mako.palette.face.custom = font != TEXT_FONT;
        cx.notify();
      });
    });
    stage.draw();
    stage.wait("all diagrams", |stage| {
      stage.read(|mako| mako.docs.notes.drawings.is_done(KINDS.len()))
    });
    for (index, kind) in KINDS.iter().enumerate() {
      let drawing = stage.read(|mako| mako.docs.notes.drawings.get(index).cloned());
      let drawing = drawing.unwrap().unwrap_or_else(|error| panic!("{kind}: {error:?}"));
      // Mermaid itself gives the words on a line of an ER diagram 14 pixels.
      assert!(
        drawing
          .sizes()
          .iter()
          .all(|size| *size == px(16.0) || (index == 4 && *size == px(14.0)))
      );
      assert!(drawing.sizes().len() > 2, "{kind}");
      assert_eq!(drawing.loose(), [], "{font}: {kind}");
    }
    stage.capture(&format!("diagrams-{font}"));
  }
  stage.turn_theme(Mode::Dark);
  stage.wait("all diagrams", |stage| {
    stage.read(|mako| mako.docs.notes.drawings.is_done(KINDS.len()))
  });
  stage.save("diagrams-dark");
}

#[test]
fn it_follows_what_happens_to_the_file() {
  let mut lab = Lab::new(1200.0, Some("One\n"));
  lab.stage.wait("the notes show", |stage| stage.shows("edit-notes"));
  lab.write_file("Two\n");
  lab
    .stage
    .wait("the new text", |stage| stage.label("notes 0").as_deref() == Some("Two"));
  let line = lab.stage.label("notes-line").unwrap();
  assert!(line.starts_with("notes.md changed outside Mako at "), "{line}");
  std::fs::remove_file(lab.docs.path().join("box/notes.md")).unwrap();
  lab.stage.wait("the file is gone", |stage| stage.shows("start-notes"));
  assert_eq!(
    lab.stage.label("notes-line").unwrap(),
    "notes.md was deleted outside Mako."
  );
  std::fs::write(lab.docs.path().join("box/notes.md"), [0xff, 0xfe, 0]).unwrap();
  lab.stage.wait("no text", |stage| stage.shows("notes-blocked"));
  let blocked = lab.stage.label("notes-blocked").unwrap();
  assert!(blocked.starts_with("Mako cannot read notes.md as text."), "{blocked}");
  assert!(!lab.stage.shows("edit-notes"));
  let large = std::fs::File::create(lab.docs.path().join("box/notes.md")).unwrap();
  large.set_len(2 << 20).unwrap();
  lab.stage.wait("too large", |stage| {
    stage
      .label("notes-blocked")
      .is_some_and(|words| words.starts_with("notes.md is too large"))
  });
  lab.stage.save("notes-large");
}

#[test]
fn it_gives_the_keyboard_to_the_answer_that_loses_nothing() {
  let mut lab = Lab::new(1200.0, Some("One\n"));
  lab.start("edit-notes");
  lab.stage.write("Mine ");
  lab.stage.click("cancel-notes");
  lab.has_keyboard("notes-go-on");
  lab.stage.save("notes-discard");
  lab.stage.press(&["enter"]);
  assert!(!lab.stage.shows("notes-ask"));
  lab.stage.write("more ");
  assert_eq!(lab.text(), "Mine more One\n");
  // The preview has no text to go back to.
  lab.stage.click("Preview");
  lab.stage.click("cancel-notes");
  lab.has_keyboard("notes-go-on");
  lab.stage.press(&["enter"]);
  lab.has_keyboard("save-notes");
  lab.stage.click("Write");
  // A save that fails takes the keyboard from nobody who types.
  let away = lab.docs.path().with_extension("away");
  std::fs::rename(lab.docs.path(), &away).unwrap();
  lab
    .stage
    .press(&[if cfg!(target_os = "macos") { "cmd-s" } else { "ctrl-s" }]);
  lab.ask();
  let before = lab.text().len();
  lab.stage.write("still ");
  assert_eq!(lab.text().len(), before + "still ".len());
  lab.stage.press(&["escape", "enter"]);
  lab.has_keyboard("notes-go-on");
  std::fs::rename(&away, lab.docs.path()).unwrap();
}

#[test]
fn it_keeps_a_diagram_open_until_the_user_leaves_or_mako_asks() {
  let mut lab = Lab::new(1200., Some(DIAGRAM));
  lab.start("edit-notes");
  lab.stage.write(" ");
  let draft = lab.text();
  lab.stage.click("Preview");
  lab.stage.wait("preview", |s| s.shows("preview 0"));
  for way in ["escape", "system close", "Quit", "restart"] {
    lab.stage.click("preview 0");
    assert!(lab.stage.shows("diagram-view"));
    lab.stage.press(&["ctrl-s", "cmd-s", "d", "e", "/", "1"]);
    assert!(lab.stage.shows("diagram-view"));
    if way == "escape" {
      lab.stage.press(&["escape"]);
    } else {
      lab.stage.leave_app(way);
      lab.ask();
      lab.stage.click("notes-go-on");
    }
    assert!(!lab.stage.shows("diagram-view"));
    assert!(lab.stage.shows("preview 0"));
    assert_eq!(lab.file(), DIAGRAM);
    assert_eq!(lab.text(), draft);
  }
}

#[test]
fn it_keeps_a_text_that_the_file_has_too_without_a_backup() {
  let mut lab = Lab::new(1200.0, Some("One\n"));
  for leaves in [false, true] {
    lab.start("edit-notes");
    lab.stage.write("Mine ");
    let text = lab.text();
    lab.write_file(&text);
    if leaves {
      lab.stage.press(&["escape", "s"]);
      lab.ask();
      lab.stage.click("notes-save-first");
    } else {
      lab.stage.click("save-notes");
    }
    lab.stage.wait("the clash", |stage| stage.shows("notes-mine"));
    lab.stage.click("notes-mine");
    assert!(!lab.stage.shows("notes-ask"));
    assert!(!lab.files().iter().any(|file| file.starts_with("notes (not kept, ")));
    if leaves {
      assert_eq!(lab.stage.read(|mako| mako.screen.clone()), Screen::Servers);
    } else {
      lab.status("Saved at ");
      lab.stage.click("cancel-notes");
    }
    assert!(!lab.is_editing());
  }
  assert_eq!(lab.file(), "Mine Mine One\n");
}

#[test]
fn it_keeps_the_caret_and_draft_when_text_grows() {
  let mut lab = Lab::new(560.0, Some("notes"));
  lab.start("edit-notes");
  lab.stage.write("ab");
  lab.stage.press(&["left"]);
  let before = lab.text();
  lab.stage.scale_text(1.5);
  lab.stage.write("X");
  assert_eq!(lab.text(), before.replace("ab", "aXb"));
  assert!(lab.is_editing());
}

#[test]
fn it_keeps_the_edit_open_while_a_save_runs() {
  let mut lab = Lab::new(1200.0, Some("One\n"));
  lab.start("edit-notes");
  lab.stage.write("Mine ");
  // The save waits until the next `draw`.
  lab.stage.press_only("save-notes");
  assert_eq!(lab.stage.label("notes-status").unwrap(), "Saving…");
  lab.stage.press_only("cancel-notes");
  assert!(lab.is_editing() && !lab.stage.shows("notes-ask"));
  lab.status("Saved at ");
  assert_eq!(lab.file(), "Mine One\n");
  lab.stage.click("cancel-notes");
  assert!(!lab.is_editing());
}

#[test]
fn it_keeps_the_open_diagram_when_a_wider_font_exceeds_the_limit() {
  let actors = (0..40)
    .map(|i| format!("participant A{i} as {}\n", "W".repeat(310)))
    .collect::<String>();
  let source = format!("```mermaid\nsequenceDiagram\n{actors}A0->>A1: hello\n```");
  let mut lab = Lab::new(1200., Some(&source));
  lab.stage.wait("picture", |s| s.shows("notes 0"));
  assert!(
    !lab.stage.shows("notes 0 reason"),
    "{:?}",
    lab.stage.label("notes 0 reason")
  );
  lab.stage.click("notes 0");
  let before = lab
    .stage
    .read(|m| m.docs.notes.drawings.full.as_ref().unwrap().drawing.clone());
  let mako = lab.stage.mako.clone();
  lab.stage.cx.update(|cx| {
    mako.update(cx, |m, cx| {
      m.fonts.name = Some(WIDE_FONT.into());
      m.palette.face.custom = true;
      m.text_scale = 1.5;
      cx.notify();
    })
  });
  lab.stage.wait("size limit", |s| s.shows("notes 0 reason"));
  assert!(
    lab
      .stage
      .read(|m| std::sync::Arc::ptr_eq(&before, &m.docs.notes.drawings.full.as_ref().unwrap().drawing))
  );
  lab.stage.press(&["escape"]);
  assert_eq!(
    lab.stage.label("notes 0 reason").as_deref(),
    Some("This diagram is too large for Mako to draw.")
  );
}

#[test]
fn it_keeps_the_other_text_away_from_the_window_thread() {
  let mut lab = Lab::new(1200.0, Some("One\n"));
  lab.start("edit-notes");
  lab.stage.write("Mine ");
  lab.write_file("Theirs\n");
  lab.stage.click("save-notes");
  lab.ask();
  let folder = lab.docs.path().join("box");
  let asides = || {
    let files = std::fs::read_dir(&folder).unwrap().flatten();
    let asides = files.filter(|file| file.file_name().to_string_lossy().starts_with("notes (not kept, "));
    let mut texts: Vec<_> = asides
      .map(|file| std::fs::read_to_string(file.path()).unwrap())
      .collect();
    texts.sort();
    texts
  };
  let mako = lab.stage.mako.clone();
  let window = lab.stage.window;
  let answer = lab.stage.cx.update_window(window, |_, window, cx| {
    mako.update(cx, |mako, cx| mako.answer_conflict(false, "More", window, cx));
    // The tests run the work of other threads only after this.
    assert_eq!(asides(), [""; 0]);
  });
  answer.unwrap();
  // The new text is in no file yet.
  lab.ask();
  assert_eq!(asides(), ["Mine One\n"]);
  lab.stage.click("notes-theirs");
  lab
    .stage
    .wait("the end of the edit", |stage| !stage.shows("save-notes"));
  assert_eq!(asides(), ["Mine One\n", "More"]);
}

#[test]
fn it_loses_neither_text_when_the_file_changes_meanwhile() {
  for keeps_mine in [true, false] {
    let mut lab = Lab::new(1200.0, Some("One\n"));
    lab.start("edit-notes");
    lab.stage.write("Mine ");
    lab.write_file("Theirs\n");
    lab.stage.click("save-notes");
    assert!(
      lab
        .ask()
        .starts_with("notes.md changed outside Mako while you were writing")
    );
    lab.stage.save("notes-conflict");
    assert_eq!(lab.file(), "Theirs\n");
    lab.stage.click(if keeps_mine { "notes-mine" } else { "notes-theirs" });
    if keeps_mine {
      lab.status("Saved at ");
    } else {
      lab
        .stage
        .wait("the end of the edit", |stage| !stage.shows("save-notes"));
    }
    assert_eq!(lab.file(), if keeps_mine { "Mine One\n" } else { "Theirs\n" });
    let files = lab.files();
    let aside = files.iter().find(|file| file.starts_with("notes (not kept, ")).unwrap();
    let aside = std::fs::read_to_string(lab.docs.path().join("box").join(aside)).unwrap();
    assert_eq!(aside, if keeps_mine { "Theirs\n" } else { "Mine One\n" });
  }
}

#[test]
fn it_never_loads_a_diagram_link_or_picture() {
  let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
  listener.set_nonblocking(true).unwrap();
  let url = format!("http://{}", listener.local_addr().unwrap());
  let source = format!(
    "```mermaid\nflowchart LR\nA --> B\nclick A \"{url}\"\n```\n\n```mermaid\nflowchart LR\nA@{{ img: \"{url}\" }}\n```"
  );
  let mut lab = Lab::new(1200., Some(&source));
  lab.stage.wait("diagram and rejected picture", |s| {
    s.shows("notes 0") && s.shows("notes 1")
  });
  lab.start("edit-notes");
  lab.stage.click("Preview");
  lab
    .stage
    .wait("preview", |s| s.shows("preview 0") && s.shows("preview 1"));
  assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
}

#[test]
fn it_opens_a_diagram_by_click_and_enter_and_returns_focus() {
  let mut lab = Lab::new(560., Some(DIAGRAM));
  lab.stage.wait("picture", |s| s.shows("notes 0"));
  lab.stage.click("notes 0");
  assert_eq!(
    lab.stage.label("diagram-view").as_deref(),
    Some("Flowchart, at full size")
  );
  for (mode, name) in [(Mode::Dark, "dark"), (Mode::Light, "light")] {
    lab.stage.turn_theme(mode);
    lab.stage.save(&format!("diagram-{name}"));
  }
  lab.stage.press(&["escape"]);
  assert!(!lab.stage.shows("diagram-view"));
  lab.stage.press(&["enter"]);
  assert!(lab.stage.shows("diagram-view"));
  lab.stage.press(&["tab", "tab", "enter"]);
  assert!(!lab.stage.shows("diagram-view"));
  lab.stage.press(&["enter"]);
  lab.write_file("No picture");
  lab
    .stage
    .wait("new text", |s| s.label("notes 0").as_deref() == Some("No picture"));
  assert!(lab.stage.shows("diagram-view"));
  lab.stage.click("diagram-close");
  assert!(!lab.stage.shows("diagram-view"));
}

#[test]
fn it_scrolls_a_full_diagram_to_each_edge() {
  let source = "```mermaid\nflowchart TD\nA --> B --> C --> D --> E --> F\nA --> G & H & I & J & K & L & M & N\n```";
  let mut lab = Lab::new(560., Some(source));
  lab.stage.wait("picture", |s| s.shows("notes 0"));
  lab.stage.click("notes 0");
  lab.stage.resize(560., 400.);
  lab.stage.draw();
  lab.stage.press(&["home"]);
  let scroll = lab
    .stage
    .read(|m| m.docs.notes.drawings.full.as_ref().unwrap().scroll.clone());
  assert!(
    scroll.max_offset().y > px(60.) && scroll.max_offset().x > px(60.),
    "{:?}",
    scroll.max_offset()
  );
  lab.stage.press(&["right", "down"]);
  assert_eq!(scroll.offset(), gpui_kit::point(px(-60.), px(-60.)));
  lab.stage.press(&["end"]);
  assert_eq!(scroll.offset(), scroll.max_offset() * -1.);
  lab.stage.press(&["home"]);
  assert_eq!(scroll.offset(), gpui_kit::point(px(0.), px(0.)));
}

#[test]
fn it_shows_diagram_reasons_in_notes_and_preview() {
  let source = "- ```mermaid\r\n  ---\r\n  title: net\r\n  ---\r\n  %% ignored\r\n  flowchart LR\r\n  A[\r\n  ```\r\n\r\n> ~~~mermaid\r\n> flowchrt\r\n> ~~~\r\n\r\n```mermaid\r\n```\r\n\r\n```rust\r\nbad\r\n```";
  let mut lab = Lab::new(1200., Some(source));
  for id in ["notes", "preview"] {
    if id == "preview" {
      lab.start("edit-notes");
      lab.stage.click("Preview");
    }
    lab
      .stage
      .wait("invalid diagram", |s| s.find(format!("{id} 2 reason")).is_some());
    assert_eq!(
      lab.stage.label(&format!("{id} 0.0.0 reason")).as_deref(),
      Some("Mako cannot read this diagram. Look at line 6.")
    );
    assert_eq!(
      lab.stage.label(&format!("{id} 1.0 reason")).as_deref(),
      Some("Mako does not know the diagram type “flowchrt”.")
    );
    assert!(lab.stage.find(format!("{id} 2 copy")).is_none());
    assert!(lab.stage.find(format!("{id} 3 reason")).is_none());
    lab.stage.save(&format!("diagram-reasons-{id}"));
  }
}

#[test]
fn it_shows_each_part_of_markdown() {
  let mut lab = Lab::new(1200.0, Some(NOTES));
  lab.stage.wait("the notes show", |stage| stage.shows("notes 0"));
  assert_eq!(lab.stage.label("notes 0").unwrap(), "What this host is for");
  assert!(lab.stage.shows("notes 2 link 1") && lab.stage.shows("notes 2 link 3"));
  lab.stage.click("notes 4 copy");
  let copied = lab
    .stage
    .cx
    .update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
  assert!(copied.unwrap().starts_with("docker run -d"));
  lab.stage.turn_theme(Mode::Dark);
  lab.stage.save("notes-dark");
  let mut narrow = Lab::new(560.0, Some(NOTES));
  narrow.stage.wait("the notes show", |stage| stage.shows("notes 0"));
  narrow.stage.turn_theme(Mode::Light);
  narrow.stage.save("notes-narrow");
  let bounds = narrow.stage.find("notes 5".into()).unwrap().bounds();
  assert!(bounds.right() <= px(560.0));
}

#[test]
fn it_starts_saves_and_reads_notes() {
  let mut lab = Lab::new(1200.0, None);
  lab.stage.wait("no notes yet", |stage| stage.shows("start-notes"));
  lab.stage.save("notes-none");
  lab.start("start-notes");
  assert!(lab.text().contains("# How to rebuild it"));
  // Each key of Mako is a letter here.
  let before = lab.text();
  let keys = "somqdebfnr123456/?+-= ";
  lab.stage.write(keys);
  assert_eq!(lab.text().len(), before.len() + keys.len());
  for key in [
    "s", "o", "m", "q", "space", "d", "e", "1", "2", "3", "4", "5", "6", "left", "end",
  ] {
    lab.stage.press(&[key]);
    assert_eq!(
      lab.stage.read(|mako| mako.screen.clone()),
      Screen::Host("box".into()),
      "{key}"
    );
    assert!(lab.is_editing(), "{key}");
  }
  assert!(lab.stage.read(|mako| mako.paused));
  lab.status("Changes not saved");
  lab.stage.save("notes-write");
  lab
    .stage
    .press(&[if cfg!(target_os = "macos") { "cmd-s" } else { "ctrl-s" }]);
  lab.status("Saved at ");
  assert_eq!(lab.file(), lab.text());
  lab.stage.click("Preview");
  assert!(lab.stage.shows("preview 0"));
  lab.stage.save("notes-preview");
  lab.stage.click("Write");
  // Escape goes to the buttons, and Tab types nothing.
  let text = lab.text();
  lab.stage.press(&["tab"]);
  assert_eq!(lab.text(), text);
  lab.stage.click("cancel-notes");
  assert!(!lab.is_editing());
  assert!(lab.stage.shows("notes 0"));
}

#[test]
fn it_leaves_no_empty_row_above_the_tabs() {
  let mut lab = Lab::new(560.0, Some(NOTES));
  lab.stage.scale_text(1.5);
  let gap = lab.stage.area("Docs of this host-tabs").top() - lab.stage.area("docs-switch").bottom();
  assert!(gap < px(40.0), "{gap:?}");
}
