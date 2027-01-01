//! What the commands for approval on this host do and say.

use std::{
  collections::BTreeMap,
  io::{IsTerminal, Write},
  path::Path,
  process::ExitCode,
  time::Duration,
};

use jiff::{Timestamp, tz::TimeZone};
use mako_files::rights;
use mako_model::{ApprovalId, Code, clean};
use mako_updater::{Updater, is_older};

use crate::{
  approvals::{self, Approvals, TakenBack, Unsaved},
  control::{self, Answer, Listed, Question, Trouble},
  folder::{self, Refusal},
  requests::{Ended, Opens, Waiting},
};

/// How often a command asks when agents start and stop at the same moment.
const TRIES: usize = 10;
/// A line is no longer than this, except for a list.
const WIDTH: usize = 78;

/// What a command says at its end.
#[derive(Debug, Eq, PartialEq)]
pub struct Reply {
  code: u8,
  is_error: bool,
  text: String,
}

impl Reply {
  /// The reason why the command did not do what the user asked.
  fn error(text: &str) -> Self {
    Self {
      code: 1,
      is_error: true,
      text: format!("mako-agent: {text}"),
    }
  }

  fn shown(text: String) -> Self {
    Self {
      code: 0,
      is_error: false,
      text,
    }
  }

  /// Writes this where it belongs, and gives the code that the command ends with.
  pub fn print(self) -> ExitCode {
    let text = wrap(&self.text);
    // Nobody is left to tell when the output is closed.
    let _ = if self.is_error {
      writeln!(std::io::stderr(), "{text}")
    } else {
      writeln!(std::io::stdout(), "{text}")
    };
    self.code.into()
  }

  const fn with_code(mut self, code: u8) -> Self {
    self.code = code;
    self
  }
}

/// Lists the approved Makos.
pub async fn approvals(folder: &Path) -> Reply {
  let (list, is_running) = match control::ask(folder, Question::Approvals).await {
    Ok(Answer::Approvals {
      approvals,
    }) => (approvals, true),
    Ok(Answer::Damaged) => return damaged(folder),
    Ok(Answer::Unread {
      reason,
    }) => return unread(folder, &reason),
    Ok(_) => return trouble(folder, Trouble::NoAnswer, "approvals"),
    Err(Trouble::NoAgent) => match approvals::read(folder) {
      Ok(list) => (
        list.into_iter().map(|approval| Listed::new(approval, false)).collect(),
        false,
      ),
      Err(refusal) => return no_list(folder, &refusal),
    },
    Err(problem) => return trouble(folder, problem, "approvals"),
  };
  let mut text = table(list, is_running);
  if !is_running {
    text += &format!(
      "\nNo agent holds {} now. This is the list an agent would read at its start.",
      folder.display()
    );
  }
  Reply::shown(text)
}

/// Approves the Mako that shows this code. With no code it shows what waits, and asks the person at the terminal.
pub async fn approve(folder: &Path, code: Option<&str>) -> Reply {
  let code = match code.map(|typed| typed.parse().map_err(|_| no_code(typed))).transpose() {
    Ok(code) => code,
    Err(reply) => return reply,
  };
  let seen = match requests(folder).await {
    Ok(seen) => seen,
    Err(reply) => return reply,
  };
  match (code, &seen[..]) {
    (_, []) => {
      let text = "No Mako asks for approval right now.\nIn Mako, open Servers, press the approval line of this host, \
                  then \"Ask for approval\". Then run this again within 10 minutes.";
      Reply::shown(text.into()).with_code(1)
    }
    (Some(code), _) => confirm_code(folder, &seen, code).await,
    _ if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() => Reply::shown(format!(
      "{}\nThis is not a terminal, so nothing was asked and nothing changed. Pass the code: {}",
      waiting(&seen),
      whole("mako-agent approve <CODE>")
    ))
    .with_code(1),
    (None, [only]) => match ask_person(&question(only)).as_deref() {
      Some("y" | "yes") => confirm(folder, &seen, only.id).await,
      Some("" | "n" | "no") => refuse(folder, only.id).await,
      _ => not_approved(),
    },
    _ => {
      let text = format!(
        "{}\nType the code that your Mako shows, or press Enter to approve none: ",
        waiting(&seen)
      );
      match ask_person(&text) {
        Some(typed) if !typed.is_empty() => match typed.parse() {
          Ok(code) => confirm_code(folder, &seen, code).await,
          Err(_) => no_code(&typed),
        },
        _ => Reply::shown("Approved none. Nothing changed.".into()).with_code(1),
      }
    }
  }
}

/// Takes back the approval with this ID, through the agent when one holds the folder.
pub async fn revoke(folder: &Path, id: Option<&str>) -> Reply {
  let Some(typed) = id else {
    let text = format!(
      "revoke needs an ID, as in {}. Run {} to see the IDs.",
      whole("mako-agent revoke 3fa9c21e"),
      whole("mako-agent approvals")
    );
    return Reply::error(&text).with_code(2);
  };
  let Ok(id) = typed.parse::<ApprovalId>() else {
    return not_listed(&clean(typed, 40));
  };
  // An agent can start between the question and the change of the file. Then the question goes to that one.
  for _ in 0..TRIES {
    let answer = control::ask(
      folder,
      Question::Revoke {
        id,
      },
    );
    let reply = match answer.await {
      Ok(answer) => revoked(folder, id, answer),
      Err(Trouble::NoAgent) => match revoke_alone(folder, id) {
        Some(reply) => reply,
        None => continue,
      },
      Err(problem) => trouble(folder, problem, &format!("revoke {id}")),
    };
    return reply;
  }
  trouble(folder, Trouble::NoAnswer, "revoke")
}

/// The text for a request that is approved now.
fn approved(id: ApprovalId, before: Option<ApprovalId>, opens: Opens) -> Reply {
  let before = before.map_or_else(String::new, |before| {
    format!("This Mako was approved before, as {before}. The new approval takes its place.\n")
  });
  let docs = if opens.docs {
    ", hardware, software, containers, open ports and change log"
  } else {
    ""
  };
  let update = if opens.update { ", and update its agent" } else { "" };
  Reply::shown(format!(
    "Approved. This Mako can see the processes{docs} of this host{update}.\n\n{before}  ID      {id}\n\n\
     Go back to Mako. It asks you one more thing before it saves the \
     approval.\nTo take this back later: {}",
    whole(&format!("mako-agent revoke {id}"))
  ))
}

/// Says that somebody else confirmed the request before this person answered.
fn approved_by_another(id: ApprovalId, code: u8) -> Reply {
  let next = if code == 0 {
    "Go back to Mako.".into()
  } else {
    format!("To take that back: {}", whole(&format!("mako-agent revoke {id}")))
  };
  Reply::shown(format!(
    "Somebody else on this host approved this request a moment ago. ID {id}. {next}"
  ))
  .with_code(code)
}

/// Shows this and reads one line in small letters, or nothing at the end of the input.
fn ask_person(text: &str) -> Option<String> {
  let mut output = std::io::stdout();
  let _ = write!(output, "{} ", wrap(text).trim_end()).and_then(|()| output.flush());
  let mut typed = String::new();
  let length = std::io::stdin().read_line(&mut typed).ok()?;
  let _ = writeln!(output);
  (length > 0).then(|| typed.trim().to_lowercase())
}

/// Lines up the columns, with two spaces between them and before the first.
fn columns(rows: &[Vec<String>]) -> String {
  let count = rows.first().map_or(0, Vec::len);
  let widths: Vec<usize> = (0..count)
    .map(|column| rows.iter().map(|row| row[column].chars().count()).max().unwrap_or(0))
    .collect();
  let mut text = String::new();
  for row in rows {
    let mut line = String::new();
    for (cell, width) in row.iter().zip(&widths) {
      line += &format!("  {cell:<width$} ");
    }
    text += line.trim_end();
    text.push('\n');
  }
  text
}

/// Approves the request that the person saw, by its ID. Another one with the same code or name is not meant.
async fn confirm(folder: &Path, seen: &[Waiting], id: ApprovalId) -> Reply {
  let question = Question::Confirm {
    id,
  };
  let how = match control::ask(folder, question).await {
    Ok(Answer::Answered {
      before,
      opens,
    }) => return approved(id, before, opens),
    Ok(Answer::Damaged) => return damaged(folder),
    Ok(Answer::Unread {
      reason,
    }) => return unread(folder, &reason),
    Ok(Answer::Ended {
      how,
    }) => how,
    Ok(_) => return trouble(folder, Trouble::Unsure, "approve"),
    Err(problem) => return trouble(folder, problem, "approve"),
  };
  let how = match how {
    Ended::Approved => return approved_by_another(id, 0),
    Ended::NotSaved(reason) => {
      return Reply::error(&format!(
        "the agent could not save the approval: {reason}. Nobody was approved. Fix that, then ask again from Mako."
      ));
    }
    Ended::RanOut => "it ran out",
    Ended::Refused => {
      return Reply::error("somebody else on this host answered this request first, with no. Nobody was approved.");
    }
    Ended::SameCode => {
      let code = seen.iter().find(|waiting| waiting.id == id).map(|waiting| waiting.code);
      return same_code(code.map_or_else(String::new, |code| code.to_string()).as_str());
    }
    Ended::WentAway => "that Mako went away",
  };
  let mut text = format!("that request ended while you looked: {how}. Nobody was approved. Ask again from Mako.");
  let now = requests(folder).await.unwrap_or_default();
  if now.iter().any(|waiting| seen.iter().all(|seen| seen.id != waiting.id)) {
    text += &format!(
      "\nAnother request came meanwhile. It is not approved. Run {} again to see it.",
      whole("mako-agent approve")
    );
  }
  Reply::error(&text)
}

/// Approves the one request that has this code.
async fn confirm_code(folder: &Path, seen: &[Waiting], code: Code) -> Reply {
  let mut same = seen.iter().filter(|waiting| waiting.code == code);
  match (same.next(), same.next()) {
    (None, _) => Reply::error(&format!(
      "no request has the code {code}. Run {} to see what waits.",
      whole("mako-agent approve")
    )),
    (Some(waiting), None) => confirm(folder, seen, waiting.id).await,
    _ => same_code(&code.to_string()),
  }
}

fn damaged(folder: &Path) -> Reply {
  Reply::error(&format!(
    "the list of approvals in {} is damaged, so the agent treats nobody as approved. To start again: delete that file, \
     restart the agent, and approve each Mako anew.",
    folder.join(approvals::FILE).display()
  ))
}

/// Says which user can run this command, on this folder. Another one would leave files that the agent cannot read.
fn foreign(folder: &Path, path: &Path, command: &str) -> String {
  let shown = folder.display();
  match rights::owner(path) {
    Some(user) => format!(
      "{shown} belongs to the user {user}, and these commands work only for that user. Run: {}",
      whole(&format!(
        "sudo -u {} mako-agent {command} --state {}",
        quote(&user),
        quote(&folder.to_string_lossy())
      ))
    ),
    None => format!("{shown} belongs to another user, and these commands work only for that user."),
  }
}

/// A time as the clock of this host shows it. One that no date fits is the start of 1970.
fn local(at: i64) -> String {
  let at = Timestamp::from_millisecond(at).unwrap_or_default();
  let at = at.to_zoned_datetime(TimeZone::system());
  at.strftime("%Y-%m-%d %H:%M").to_string()
}

/// Says how to find the agent, which may run as another user on a folder of its own. The command looked in one folder.
fn no_agent(folder: &Path, command: &str) -> String {
  let find = if cfg!(windows) {
    format!(
      "If it runs as another user or on another folder, Task Manager shows both under Details, in the columns \"User \
       name\" and \"Command line\". Then run this as that user: {}",
      whole(&format!("mako-agent.exe --state <folder> {command}"))
    )
  } else {
    // Linux cuts a long name short unless the column is wide.
    let user = if cfg!(target_os = "linux") { "user:32" } else { "user" };
    let usual = if cfg!(target_os = "macos") {
      "Library/Application Support/mako-agent"
    } else {
      ".local/state/mako-agent"
    };
    format!(
      "It may run as another user or on another folder. To see its user, its program and the folder after --state:\n  \
       ps -eo {user},args | grep mako-agent\nThen run:\n  sudo -u <user> -- <program> --state <folder> \
       {command}\nWith no --state there, look for MAKO_AGENT_STATE in its service. Without that too, the folder is \
       most likely {} in the home of that user.",
      whole(usual)
    )
  };
  format!(
    "no agent that knows approval holds {}. This command looked only there.\n{find}\nIf the agent was just updated, \
     restart it.\nIf no agent runs on this host, start one.",
    folder.display()
  )
}

fn no_code(typed: &str) -> Reply {
  Reply::error(&format!(
    "\"{}\" is not a code. A code looks like 7KQM-2XRD: eight letters and digits, without I, L, O and U.",
    clean(typed, 40)
  ))
  .with_code(2)
}

/// Why this command got no list out of the file.
fn no_list(folder: &Path, refusal: &Refusal) -> Reply {
  match refusal {
    Refusal::Unread(_, error) => unread(folder, &approvals::reason(error)),
    _ => damaged(folder),
  }
}

fn not_approved() -> Reply {
  Reply::shown(format!(
    "Not approved. Nothing changed.\nIf the codes differed, somebody may be between that Mako and this host.\nDo not \
     ask again over the same network until you know why.\nTo see who is approved here: {}",
    whole("mako-agent approvals")
  ))
  .with_code(1)
}

fn not_listed(id: &str) -> Reply {
  Reply::error(&format!(
    "no approval has the ID {id}. Run {} to see the IDs.",
    whole("mako-agent approvals")
  ))
}

/// What a person has to compare before one request is approved.
fn question(waiting: &Waiting) -> String {
  let Waiting {
    address,
    code,
    left,
    name,
    ..
  } = waiting;
  let left = match left.as_secs() / 60 {
    0 => "less than a minute".into(),
    1 => "1 more minute".into(),
    minutes => format!("{minutes} more minutes"),
  };
  format!(
    "A Mako asks this agent for approval.\n\n  Code    {code}\n  Name    {name} (a name it gave itself, which proves \
     nothing)\n  From    {address}\n  Waits   {left}\n\nLook at the window of the Mako you asked from. Does it show the \
     code\n{code}, in both groups?\nAnswer no if the codes differ, or if you did not just ask from a Mako.\nSomebody may \
     then be between that Mako and this host.\n\nSame code? [y/N]"
  )
}

/// A word as a shell takes it, in single quotes when it holds more than letters, digits and `-./_:@+=,%`.
fn quote(word: &str) -> String {
  let is_plain = |sign: char| sign.is_ascii_alphanumeric() || "-./_:@+=,%".contains(sign);
  if !word.is_empty() && word.chars().all(is_plain) {
    return word.to_owned();
  }
  format!("'{}'", word.replace('\'', r"'\''"))
}

/// Ends this request, since the person said no.
async fn refuse(folder: &Path, id: ApprovalId) -> Reply {
  let question = Question::Refuse {
    id,
  };
  match control::ask(folder, question).await {
    Ok(Answer::Ended {
      how: Ended::Approved,
    }) => approved_by_another(id, 1),
    // It is over in every other case, so nobody was approved.
    Ok(
      Answer::Answered {
        ..
      }
      | Answer::Ended {
        ..
      },
    ) => not_approved(),
    Ok(Answer::Damaged) => damaged(folder),
    Ok(Answer::Unread {
      reason,
    }) => unread(folder, &reason),
    Ok(_) => trouble(folder, Trouble::Unsure, "approve"),
    Err(problem) => trouble(folder, problem, "approve"),
  }
}

/// What waits for an answer now, with the longest time left first.
async fn requests(folder: &Path) -> Result<Vec<Waiting>, Reply> {
  match control::ask(folder, Question::Requests).await {
    Ok(Answer::Damaged) => Err(damaged(folder)),
    Ok(Answer::Unread {
      reason,
    }) => Err(unread(folder, &reason)),
    Ok(Answer::Requests {
      requests,
    }) => Ok(requests),
    Ok(_) => Err(trouble(folder, Trouble::NoAnswer, "approve")),
    Err(problem) => Err(trouble(folder, problem, "approve")),
  }
}

/// Changes the file itself. No agent can start to read it meanwhile. It gives nothing when an agent was faster.
fn revoke_alone(folder: &Path, id: ApprovalId) -> Option<Reply> {
  let not_there = || {
    let mut reply = not_listed(&id.to_string());
    reply.text += &format!("\nNo agent holds {} now.", folder.display());
    reply
  };
  let not_written = |reason: &str| {
    Reply::error(&format!(
      "could not write {}: {reason}. Nothing changed, and {id} still counts.",
      folder.join(approvals::FILE).display()
    ))
  };
  // This looks first, so that a wrong folder stays as it is.
  match approvals::read(folder) {
    Ok(list) if list.iter().all(|approval| approval.id != id) => return Some(not_there()),
    Ok(_) => {}
    Err(refusal) => return Some(no_list(folder, &refusal)),
  }
  let approvals = match folder::hold_within(folder, Duration::from_millis(200)) {
    Ok(hold) => Approvals::open(Ok(hold)),
    Err(Refusal::Busy(_)) => return None,
    Err(Refusal::Unknown(_, error)) => return Some(not_written(&approvals::reason(&error))),
    Err(refusal) => return Some(trouble(folder, refusal.into(), &format!("revoke {id}"))),
  };
  if let Some(refusal) = approvals.refusal() {
    return Some(no_list(folder, refusal));
  }
  Some(match approvals.take_back(id) {
    None => not_there(),
    Some(TakenBack {
      approval,
      saved: Ok(()),
    }) => Reply::shown(format!(
      "Took back {id} ({}) in {}. No agent holds that folder now. An agent that starts there will not know this Mako.",
      approval.name,
      folder.display()
    )),
    Some(TakenBack {
      saved: Err(Unsaved::Failed(reason)),
      ..
    }) => not_written(&reason),
    Some(TakenBack {
      saved: Err(unsaved), ..
    }) => Reply::error(&format!(
      "took back {id} in {}, but {unsaved}. After a power cut, run {} to see whether it came back.",
      folder.join(approvals::FILE).display(),
      whole("mako-agent approvals")
    )),
  })
}

/// What the agent did with the order to take back an approval.
fn revoked(folder: &Path, id: ApprovalId, answer: Answer) -> Reply {
  match answer {
    Answer::Damaged => damaged(folder),
    Answer::Unread {
      reason,
    } => unread(folder, &reason),
    Answer::NotListed => not_listed(&id.to_string()),
    Answer::Revoked {
      is_connected,
      name,
      not_saved: None,
    } => Reply::shown(format!(
      "Took back {id} ({name}). {}",
      if is_connected {
        "That Mako is connected and was told. It sees only the basics of this host now."
      } else {
        "That Mako is not connected. It learns of this when it connects."
      }
    )),
    Answer::Revoked {
      not_saved: Some(reason),
      ..
    } => Reply::error(&format!(
      "took back {id} in the running agent, but could not save that: {reason}. The approval may come back when \
       the agent restarts. Fix that, then run this again."
    )),
    _ => trouble(folder, Trouble::Unsure, "revoke"),
  }
}

fn same_code(code: &str) -> Reply {
  Reply::error(&format!(
    "two requests have the code {code}, so neither can be approved. Cancel in Mako and ask again. That gives a new code."
  ))
}

/// The list as a person reads it, with the newest approval first.
fn table(mut list: Vec<Listed>, is_running: bool) -> String {
  if list.is_empty() {
    return "No Mako is approved on this agent.".into();
  }
  list.sort_by_key(|listed| std::cmp::Reverse(listed.at));
  let mut rows = vec![vec![
    "ID".into(),
    "Name".into(),
    "Approved".into(),
    "Connected now".into(),
  ]];
  let mut names = BTreeMap::<&str, usize>::new();
  for listed in &list {
    if !listed.is_taken_back {
      *names.entry(&listed.name).or_default() += 1;
    }
    let state = match (listed.is_taken_back, is_running, listed.is_connected) {
      (true, ..) => "taken back, not saved",
      (_, false, _) => "not known",
      (_, _, true) => "yes",
      (_, _, false) => "no",
    };
    rows.push(vec![
      listed.id.to_string(),
      listed.name.clone(),
      local(listed.at),
      state.into(),
    ]);
  }
  let head = match names.values().sum() {
    0 => "No Mako is approved on this agent.".into(),
    1 => "1 Mako is approved on this agent.".into(),
    count => format!("{count} Makos are approved on this agent."),
  };
  let mut text = format!(
    "{head}\n\n{}\nTo take one back: {}",
    columns(&rows),
    whole("mako-agent revoke <ID>")
  );
  for (name, count) in names.into_iter().filter(|(_, count)| *count > 1) {
    let count = if count == 2 { "Two".into() } else { count.to_string() };
    text += &format!(
      "\n{count} are named {name}. The date and \"Connected now\" tell them apart. A computer that lost its key gets a \
       new approval, and the old one stays until you take it back."
    );
  }
  for listed in list.iter().filter(|listed| listed.is_taken_back) {
    text += &format!(
      "\n{0} was taken back, but that is not saved. It may come back when the agent restarts. Run {1} again.",
      listed.id,
      whole(&format!("mako-agent revoke {}", listed.id))
    );
  }
  text
}

/// Why this command cannot do its work here.
fn trouble(folder: &Path, trouble: Trouble, command: &str) -> Reply {
  let shown = folder.display();
  let text = match trouble {
    Trouble::NoAgent => no_agent(folder, command),
    Trouble::NoAnswer if command.starts_with("revoke") => format!(
      "an agent holds {shown} but does not answer. Nothing changed. Stop or restart the agent, then run this again."
    ),
    Trouble::NoAnswer => {
      format!("an agent holds {shown} but does not answer. Try again in a moment. If it stays so, restart the agent.")
    }
    Trouble::NoEntry => format!(
      "this user may not look into {shown}. Run the command as the user that the agent runs as, such as with {}.",
      whole("sudo -u <user>")
    ),
    Trouble::OtherVersion(version) => format!(
      "the agent that runs is {} and this command is {}, and they do not understand each other.{}",
      clean(&version, 40),
      Updater::VERSION,
      if is_older(&version, Updater::VERSION) {
        " The agent is the older one. Restart it, so that it runs the new program."
      } else if is_older(Updater::VERSION, &version) {
        " This command is the older one. Run the program that the agent runs."
      } else {
        ""
      }
    ),
    Trouble::Refused(Refusal::Foreign(path)) => foreign(folder, &path, command),
    Trouble::Refused(Refusal::Key(path)) => format!(
      "others can read or write {}, so the key of the agent in it is no secret, and the agent offers no approval. Do \
       not only close the file, since somebody may have a copy.\nStop the agent, delete that file and start the agent \
       again. It then makes a new key, and each Mako that it approved has to ask again.\nUntil then it goes on showing \
       its stats with the old key.",
      path.display()
    ),
    Trouble::Refused(Refusal::Open(_)) => format!(
      "others can write to {shown}, so the agent offers no approval.\nOn Linux and macOS: {}, and {} on the files in it.\nOn macOS also: {}, which takes away access lists.\n\
       On Windows: in the Security tab of the folder, leave only the user that the agent runs as, SYSTEM and \
       Administrators.\nThen restart the agent.",
      whole(&format!("chmod 700 {}", quote(&folder.to_string_lossy()))),
      whole("chmod 600"),
      whole(&format!("chmod -RN {}", quote(&folder.to_string_lossy())))
    ),
    Trouble::Refused(Refusal::NoLock(_)) => format!(
      "the agent cannot hold {shown} for itself on this file system, so it offers no approval. Move the folder to a \
       local disk, and start the agent with {}.",
      whole("--state <folder>")
    ),
    Trouble::Refused(refusal) => refusal.to_string(),
    Trouble::Unsure => format!(
      "the agent that holds {shown} got this but did not say how it went. Run {} to see.",
      whole("mako-agent approvals")
    ),
  };
  Reply::error(&text)
}

/// The list may be sound, so this does not say to delete it.
fn unread(folder: &Path, reason: &str) -> Reply {
  Reply::error(&format!(
    "cannot read {}: {reason}. So nobody counts as approved, but the list may still be sound. Make sure that the user \
     the agent runs as can read that file. Then restart the agent, or try again if none runs.",
    folder.join(approvals::FILE).display()
  ))
}

/// Every request that waits, in columns.
fn waiting(seen: &[Waiting]) -> String {
  let mut rows = vec![vec!["Code".into(), "Name".into(), "From".into(), "Waits".into()]];
  rows.extend(seen.iter().map(|waiting| {
    let left = match waiting.left.as_secs() / 60 {
      0 => "<1 min".into(),
      minutes => format!("{minutes} min"),
    };
    vec![
      waiting.code.to_string(),
      waiting.name.clone(),
      waiting.address.to_string(),
      left,
    ]
  }));
  let head = match seen.len() {
    1 => "1 Mako asks".into(),
    count => format!("{count} Makos ask"),
  };
  format!(
    "{head} this agent for approval. A name proves nothing: pick by code.\n\n{}",
    columns(&rows)
  )
}

/// Keeps a command on one line, so that a person can copy it.
fn whole(command: &str) -> String {
  command.replace(' ', "\u{a0}")
}

/// Breaks each line at spaces. A line that starts with one belongs to a list and stays as it is.
fn wrap(text: &str) -> String {
  let mut wrapped = Vec::new();
  for line in text.lines() {
    if line.starts_with(' ') {
      wrapped.push(line.to_owned());
      continue;
    }
    let mut start = String::new();
    for word in line.split(' ') {
      if !start.is_empty() && start.chars().count() + 1 + word.chars().count() > WIDTH {
        wrapped.push(std::mem::take(&mut start));
      } else if !start.is_empty() {
        start.push(' ');
      }
      start += word;
    }
    wrapped.push(start);
  }
  wrapped.join("\n").replace('\u{a0}', " ")
}

#[cfg(test)]
mod tests {
  use super::*;

  fn listed(at: i64, id: &str, name: &str) -> Listed {
    Listed {
      at,
      id: id.parse().unwrap(),
      is_connected: at == 0,
      is_taken_back: false,
      name: name.into(),
    }
  }

  mod approved {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_names_only_what_the_approval_opens() {
      // The last one is the answer of an agent that does not say it.
      let cases = [
        (
          r#"{"type":"answered","before":null,"opens":{"docs":true,"update":true}}"#,
          "Approved. This Mako can see the processes, hardware, software, containers,\nopen ports and change log of \
           this host, and update its agent.",
        ),
        (
          r#"{"type":"answered","before":null,"opens":{"docs":false,"update":true}}"#,
          "Approved. This Mako can see the processes of this host, and update its agent.",
        ),
        (
          r#"{"type":"answered","before":null}"#,
          "Approved. This Mako can see the processes of this host.",
        ),
      ];
      for (answer, expected) in cases {
        let Answer::Answered {
          before,
          opens,
        } = serde_json::from_str(answer).unwrap()
        else {
          panic!("{answer}");
        };
        let said = wrap(&super::super::approved("3fa9c21e".parse().unwrap(), before, opens).text);
        assert_eq!(said.split("\n\n").next(), Some(expected));
      }
    }
  }

  mod local {
    use std::process::Command;

    use pretty_assertions::assert_eq;

    use super::*;

    /// The day and the time that the system itself gives for this second.
    fn of_system(second: i64) -> String {
      let output = if cfg!(windows) {
        let time =
          format!("[DateTimeOffset]::FromUnixTimeSeconds({second}).ToLocalTime().ToString('yyyy-MM-dd HH:mm')");
        Command::new("powershell")
          .args(["-NoProfile", "-Command", &time])
          .output()
      } else {
        let time = if cfg!(target_os = "macos") {
          ["-r".into(), second.to_string()]
        } else {
          ["-d".into(), format!("@{second}")]
        };
        Command::new("/bin/date").args(time).arg("+%Y-%m-%d %H:%M").output()
      };
      String::from_utf8(output.unwrap().stdout).unwrap().trim().into()
    }

    #[test]
    fn it_shows_the_start_of_1970_for_a_time_that_no_date_fits() {
      for at in [i64::MIN, 253_402_300_800_000, i64::MAX] {
        assert_eq!(local(at), local(0));
      }
    }

    #[test]
    fn it_shows_the_time_that_the_system_shows() {
      // A day in winter and one in summer.
      for second in [1_768_478_400, 1_784_116_800] {
        assert_eq!(local(second * 1000), of_system(second));
      }
    }
  }

  mod quote {
    use pretty_assertions::assert_eq;

    use super::*;

    // Windows has neither `sudo` nor `chmod`, and knows no other owner of a folder.
    #[cfg(unix)]
    #[test]
    fn it_gives_the_folder_and_the_id_in_the_command_for_another_user() {
      let folder = Path::new("/home/one/my state");
      let said = wrap(&foreign(folder, Path::new("/"), "revoke 3fa9c21e"));
      assert!(
        said.contains("sudo -u '#0' mako-agent revoke 3fa9c21e --state '/home/one/my state'"),
        "{said}"
      );
      let trouble = Trouble::Refused(Refusal::Open(folder.into()));
      let said = wrap(&super::super::trouble(folder, trouble, "approvals").text);
      assert!(said.contains("chmod 700 '/home/one/my state'"), "{said}");
    }

    #[test]
    fn it_quotes_a_word_that_a_shell_would_split_or_change() {
      let cases = [
        ("/home/one/state", "/home/one/state"),
        ("/home/one/my state", "'/home/one/my state'"),
        ("#1001", "'#1001'"),
        ("it's", r"'it'\''s'"),
        ("$HOME", "'$HOME'"),
        ("", "''"),
      ];
      for (word, quoted) in cases {
        assert_eq!(quote(word), quoted, "{word}");
      }
    }
  }

  mod table {
    use pretty_assertions::assert_eq;

    use super::*;

    /// One that was taken back, but is still in the file.
    fn lost() -> Listed {
      let mut lost = listed(2, "51c0d2ef", "desk");
      lost.is_taken_back = true;
      lost
    }

    #[test]
    fn it_counts_no_approval_that_was_taken_back() {
      let text = table(vec![lost()], true);
      assert!(text.starts_with("No Mako is approved on this agent."), "{text}");
      assert!(text.contains("taken back, not saved"));
      assert!(text.contains(&whole("mako-agent revoke 51c0d2ef")));
      assert!(!text.contains("are named"));
      let one = table(vec![lost(), listed(0, "9d04b7aa", "desk")], true);
      assert!(one.starts_with("1 Mako is approved on this agent."), "{one}");
      assert!(!one.contains("are named"));
    }

    #[test]
    fn it_says_what_is_special_about_a_row() {
      let text = table(
        vec![listed(1, "3fa9c21e", "desk"), listed(0, "9d04b7aa", "desk"), lost()],
        false,
      );
      assert!(text.contains("taken back, not saved") && text.contains("not known"));
      assert!(text.contains("Two are named desk."));
      assert!(text.starts_with("2 Makos are approved on this agent."), "{text}");
      assert!(text.contains("51c0d2ef was taken back, but that is not saved. It may come back"));
      assert_eq!(table(Vec::new(), true), "No Mako is approved on this agent.");
      assert!(table(vec![listed(0, "9d04b7aa", "desk")], true).starts_with("1 Mako is approved"));
    }

    #[test]
    fn it_shows_the_newest_first_in_columns() {
      let at = mako_model::now();
      let list = vec![listed(0, "9d04b7aa", "laptop"), listed(at, "3fa9c21e", "aaron-desk")];
      let expected = format!(
        "2 Makos are approved on this agent.\n\n  ID         Name         Approved           Connected now\n  3fa9c21e   \
         aaron-desk   {}   no\n  9d04b7aa   laptop       {}   yes\n\nTo take one back: mako-agent revoke <ID>",
        local(at),
        local(0)
      );
      assert_eq!(wrap(&table(list, true)), expected);
    }
  }

  mod trouble {
    use super::*;

    #[test]
    fn it_asks_for_a_new_key_when_others_could_read_the_old_one() {
      let folder = Path::new("state");
      let trouble = |refusal| {
        let said = super::super::trouble(folder, Trouble::Refused(refusal), "approvals").text;
        // The lines can break anywhere.
        said.split_whitespace().collect::<Vec<_>>().join(" ")
      };
      let said = trouble(Refusal::Key(folder.join("identity.json")));
      let file = folder.join("identity.json").display().to_string();
      assert!(said.contains(&file) && said.contains("delete that file"), "{said}");
      assert!(!said.contains("chmod"), "{said}");
      let said = trouble(Refusal::Open(folder.into()));
      assert!(said.contains("chmod 700") && !said.contains("delete"), "{said}");
    }

    #[test]
    fn it_says_which_of_two_versions_is_the_older_one() {
      let say = |version: &str| {
        let trouble = Trouble::OtherVersion(version.into());
        super::super::trouble(Path::new("/state"), trouble, "approve").text
      };
      assert!(say("26.12.2").contains("The agent is the older one."));
      assert!(say("99.1.0").contains("This command is the older one."));
      assert!(say(&format!("{}-rc.1", Updater::VERSION)).contains("The agent is the older one."));
      for version in [Updater::VERSION, "", "new"] {
        assert!(
          say(version).ends_with("they do not understand each other."),
          "{version}"
        );
      }
    }
  }

  mod wrap {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_breaks_a_long_line_and_keeps_a_command_whole() {
      let long = format!(
        "{} Run {}.\n  a list {}",
        "word ".repeat(13).trim(),
        whole("mako-agent approvals"),
        "x".repeat(99)
      );
      let wrapped = wrap(&long);
      let lines: Vec<&str> = wrapped.lines().collect();
      assert_eq!(lines[1], "mako-agent approvals.");
      assert!(lines[0].len() <= WIDTH);
      assert_eq!(lines[2].len(), 9 + 99);
    }
  }
}
