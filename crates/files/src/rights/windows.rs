use std::{
  ffi::{OsStr, c_void},
  fs::{File, OpenOptions},
  io::{Error, ErrorKind, Result},
  os::windows::{
    ffi::OsStrExt,
    fs::OpenOptionsExt,
    io::{AsRawHandle, FromRawHandle},
  },
  path::Path,
  ptr::{null, null_mut},
};

use windows_sys::Win32::{
  Foundation::{
    CloseHandle, GENERIC_ALL, GENERIC_EXECUTE, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE, LocalFree,
  },
  Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
    Authorization::{
      ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW,
      GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW,
    },
    DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetSecurityDescriptorDacl, GetTokenInformation, INHERIT_ONLY_ACE,
    INHERITED_ACE, IsWellKnownSid, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSID,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser, WinBuiltinAdministratorsSid, WinCreatorOwnerRightsSid,
    WinCreatorOwnerSid, WinLocalSystemSid,
  },
  Storage::FileSystem::{
    CREATE_NEW, CreateDirectoryW, CreateFileW, DELETE, FILE_APPEND_DATA, FILE_ATTRIBUTE_NORMAL, FILE_DELETE_CHILD,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_DATA, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA, WRITE_DAC, WRITE_OWNER,
  },
  System::Threading::{GetCurrentProcess, OpenProcessToken},
};

use super::Rights;

/// The kinds of entry in an access list, from `winnt.h`. The kinds that deny only take rights away.
const ALLOWED: u8 = 0;
const ALLOWED_CALLBACK: u8 = 9;
const DENIED: [u8; 4] = [1, 6, 10, 12];
const READ: u32 = FILE_READ_DATA | GENERIC_READ | GENERIC_ALL;
/// Windows takes about 250 characters for a folder, unless the path starts with `\\\\?\\`.
const SHORT_PATH: usize = 240;
/// Each right that changes a file or a folder, what is in it, or who may do so.
const WRITE: u32 = FILE_WRITE_DATA
  | FILE_APPEND_DATA
  | FILE_WRITE_EA
  | FILE_WRITE_ATTRIBUTES
  | FILE_DELETE_CHILD
  | DELETE
  | WRITE_DAC
  | WRITE_OWNER
  | GENERIC_WRITE
  | GENERIC_ALL;

/// Memory that Windows made and that this program has to free.
struct Local(*mut c_void);

impl Drop for Local {
  fn drop(&mut self) {
    // SAFETY: Windows gave this pointer as one to free with `LocalFree`, and nothing else frees it.
    unsafe {
      LocalFree(self.0);
    }
  }
}

/// The owner and the access list of a file or folder.
struct Security {
  /// Holds the memory that the other two point into.
  _descriptor: Local,
  list: *mut ACL,
  owner: PSID,
}

impl Security {
  fn read(path: &Path) -> Result<Self> {
    let (mut descriptor, mut list, mut owner) = (null_mut(), null_mut(), null_mut());
    // SAFETY: the path ends with a zero, and each pointer is to a variable that lives longer than the call.
    let code = unsafe {
      GetNamedSecurityInfoW(
        name(path).as_ptr(),
        SE_FILE_OBJECT,
        OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
        &mut owner,
        null_mut(),
        &mut list,
        null_mut(),
        &mut descriptor,
      )
    };
    check(code)?;
    Ok(Self {
      list,
      owner,
      _descriptor: Local(descriptor),
    })
  }

  fn read_open(file: &File) -> Result<Self> {
    let (mut descriptor, mut list, mut owner) = (null_mut(), null_mut(), null_mut());
    // SAFETY: the file is open, and each pointer is to a variable that lives longer than the call.
    let code = unsafe {
      GetSecurityInfo(
        file.as_raw_handle(),
        SE_FILE_OBJECT,
        OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
        &mut owner,
        null_mut(),
        &mut list,
        null_mut(),
        &mut descriptor,
      )
    };
    check(code)?;
    Ok(Self {
      list,
      owner,
      _descriptor: Local(descriptor),
    })
  }

  /// The entries of the access list, or nothing when there is no list and so everybody may do everything.
  fn entries(&self) -> Result<Option<Vec<*mut ACCESS_ALLOWED_ACE>>> {
    if self.list.is_null() {
      return Ok(None);
    }
    // SAFETY: the list lives as long as `self`.
    let count = unsafe { (*self.list).AceCount };
    (0..u32::from(count))
      .map(|index| {
        let mut entry = null_mut();
        // SAFETY: the index is within the list.
        ok(unsafe { GetAce(self.list, index, &mut entry) })?;
        Ok(entry.cast())
      })
      .collect::<Result<_>>()
      .map(Some)
  }
}

/// The user that this program runs as.
struct User(Vec<u64>);

impl User {
  fn new() -> Result<Self> {
    // Words of eight bytes, since the buffer starts with a pointer. A SID has at most 68 bytes.
    let mut buffer = vec![0_u64; 32];
    let mut token = null_mut();
    let mut length = 0;
    // SAFETY: the buffer is as long as the call hears, and the token is closed once.
    unsafe {
      ok(OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token))?;
      let result = ok(GetTokenInformation(
        token,
        TokenUser,
        buffer.as_mut_ptr().cast(),
        (buffer.len() * 8) as u32,
        &mut length,
      ));
      CloseHandle(token);
      result?;
    }
    Ok(Self(buffer))
  }

  /// Whether this is the user, the system or its administrators, who can do everything anyway.
  fn is_trusted(&self, sid: PSID) -> bool {
    // SAFETY: the callers pass a SID that Windows gave them and that still lives.
    unsafe {
      EqualSid(sid, self.sid()) != 0
        || [
          WinBuiltinAdministratorsSid,
          WinCreatorOwnerRightsSid,
          WinCreatorOwnerSid,
          WinLocalSystemSid,
        ]
        .into_iter()
        .any(|known| IsWellKnownSid(sid, known) != 0)
    }
  }

  fn sid(&self) -> PSID {
    // SAFETY: `new` filled the buffer with a `TOKEN_USER`.
    unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
  }
}

/// Makes a new file that only this user, the system and its administrators can open.
pub fn create_file(path: &Path) -> Result<File> {
  let descriptor = private()?;
  // SAFETY: the path ends with a zero, and the descriptor lives longer than the call.
  let handle = unsafe {
    CreateFileW(
      name(path).as_ptr(),
      GENERIC_READ | GENERIC_WRITE,
      FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
      &attributes(&descriptor),
      CREATE_NEW,
      FILE_ATTRIBUTE_NORMAL,
      null_mut(),
    )
  };
  if handle == INVALID_HANDLE_VALUE {
    return Err(Error::last_os_error());
  }
  // SAFETY: the handle is open, and the file is the only one to close it.
  Ok(unsafe { File::from_raw_handle(handle) })
}

/// Makes a folder that only this user, the system and its administrators can open, unless it is there.
pub fn create_folder(path: &Path) -> Result<()> {
  if let Some(parent) = path.parent() {
    std::fs::create_dir_all(parent)?;
  }
  let descriptor = private()?;
  // SAFETY: the path ends with a zero, and the descriptor lives longer than the call.
  match ok(unsafe { CreateDirectoryW(name(path).as_ptr(), &attributes(&descriptor)) }) {
    Err(error) if error.kind() == ErrorKind::AlreadyExists && path.is_dir() => Ok(()),
    result => result,
  }
}

/// Gives this user, the system and its administrators all rights, and nobody else any.
pub fn make_private(path: &Path) -> Result<()> {
  let descriptor = private()?;
  let (mut is_default, mut is_there, mut list) = (0, 0, null_mut());
  // SAFETY: the path ends with a zero, each pointer is to a variable that lives longer than the call, and the list lives
  // as long as `descriptor`.
  unsafe {
    ok(GetSecurityDescriptorDacl(
      descriptor.0,
      &mut is_there,
      &mut list,
      &mut is_default,
    ))?;
    check(SetNamedSecurityInfoW(
      name(path).as_ptr(),
      SE_FILE_OBJECT,
      DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
      null_mut(),
      null_mut(),
      list,
      null(),
    ))
  }
}

/// Opens a file to read it, and never what a link leads to.
pub fn open_itself(path: &Path) -> Result<File> {
  OpenOptions::new()
    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
    .read(true)
    .open(path)
}

/// Windows has no command that runs a program as another user in one line, so the name would help nobody.
pub fn owner(_: &Path) -> Option<String> {
  None
}

pub fn read(path: &Path) -> Result<Rights> {
  rights(&Security::read(path)?, &User::new()?)
}

/// Does as `read` for the file that is open, whatever is at its path now.
pub fn read_open(file: &File) -> Result<Rights> {
  rights(&Security::read_open(file)?, &User::new()?)
}

/// Takes the right of others to write, and leaves their other rights. What the folder above handed down becomes part of
/// this list itself, and later changes to that folder no longer reach it.
pub fn stop_others_writing(path: &Path) -> Result<()> {
  let security = Security::read(path)?;
  take_write(&security, &User::new()?)?;
  // SAFETY: the path ends with a zero, and the list lives as long as `security`.
  check(unsafe {
    SetNamedSecurityInfoW(
      name(path).as_ptr(),
      SE_FILE_OBJECT,
      DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
      null_mut(),
      null_mut(),
      security.list,
      null(),
    )
  })
}

fn attributes(descriptor: &Local) -> SECURITY_ATTRIBUTES {
  SECURITY_ATTRIBUTES {
    bInheritHandle: 0,
    lpSecurityDescriptor: descriptor.0,
    nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
  }
}

fn check(code: u32) -> Result<()> {
  if code == 0 {
    Ok(())
  } else {
    Err(Error::from_raw_os_error(code as i32))
  }
}

/// Whether this entry is of a kind that lets somebody in and has a mask and a SID in the usual places.
fn has_sid(entry: *mut ACCESS_ALLOWED_ACE) -> bool {
  // SAFETY: the entry comes from a list that still lives, and each kind of entry starts with a header.
  matches!(unsafe { (*entry).Header.AceType }, ALLOWED | ALLOWED_CALLBACK)
}

/// The path as Windows takes it. A long one has to be written in full.
fn name(path: &Path) -> Vec<u16> {
  let full = || Some(path.parent()?.canonicalize().ok()?.join(path.file_name()?));
  if path.as_os_str().len() > SHORT_PATH
    && let Some(full) = full()
  {
    return wide(full.as_os_str());
  }
  wide(path.as_os_str())
}

fn ok(result: i32) -> Result<()> {
  if result == 0 {
    Err(Error::last_os_error())
  } else {
    Ok(())
  }
}

/// What an entry lets somebody else do here, or nothing when it gives nobody else a right.
fn others_mask(entry: *mut ACCESS_ALLOWED_ACE, user: &User) -> Option<u32> {
  // SAFETY: as in `has_sid`.
  let ACE_HEADER {
    AceFlags: flags,
    AceType: kind,
    ..
  } = unsafe { (*entry).Header };
  if u32::from(flags) & INHERIT_ONLY_ACE != 0 || DENIED.contains(&kind) {
    return None;
  }
  if !has_sid(entry) {
    // Nobody knows whom it lets in.
    return Some(READ | WRITE);
  }
  // SAFETY: these two kinds have a mask and a SID in these places.
  (!user.is_trusted(sid(entry))).then(|| unsafe { (*entry).Mask })
}

/// Reads a list of rights as Windows writes it.
fn parse(rights: &str) -> Result<Local> {
  let mut descriptor = null_mut();
  // SAFETY: the text ends with a zero, and the descriptor outlives the call.
  ok(unsafe {
    ConvertStringSecurityDescriptorToSecurityDescriptorW(
      wide(rights.as_ref()).as_ptr(),
      SDDL_REVISION_1,
      &mut descriptor,
      null_mut(),
    )
  })?;
  Ok(Local(descriptor))
}

/// The rights of what this program makes: all for its user, the system and its administrators, and none from above.
fn private() -> Result<Local> {
  let user = User::new()?;
  let mut text = null_mut();
  // SAFETY: the SID lives as long as `user`.
  ok(unsafe { ConvertSidToStringSidW(user.sid(), &mut text) })?;
  let text = Local(text.cast());
  // SAFETY: the text ends with a zero.
  let sid = unsafe {
    let start = text.0.cast::<u16>();
    let length = (0..).take_while(|index| *start.add(*index) != 0).count();
    String::from_utf16_lossy(std::slice::from_raw_parts(start, length))
  };
  parse(&format!(
    "O:{sid}D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"
  ))
}

/// What a list lets others than this user do.
fn rights(security: &Security, user: &User) -> Result<Rights> {
  let mut rights = Rights {
    is_own: user.is_trusted(security.owner),
    is_read_by_others: false,
    is_written_by_others: false,
  };
  let Some(entries) = security.entries()? else {
    return Ok(Rights {
      is_read_by_others: true,
      is_written_by_others: true,
      ..rights
    });
  };
  for entry in entries {
    if let Some(mask) = others_mask(entry, user) {
      rights.is_read_by_others |= mask & READ != 0;
      rights.is_written_by_others |= mask & WRITE != 0;
    }
  }
  Ok(rights)
}

const fn sid(entry: *mut ACCESS_ALLOWED_ACE) -> PSID {
  // SAFETY: this only works out an address. The SID starts where `SidStart` is.
  unsafe { (&raw mut (*entry).SidStart).cast() }
}

/// Takes the right of others to write from the list in memory. When it cannot, the list stays as it is.
fn take_write(security: &Security, user: &User) -> Result<()> {
  let Some(entries) = security.entries()? else {
    // There is no list to change, and one for this user alone would take more than the right to write.
    return Err(ErrorKind::PermissionDenied.into());
  };
  // An entry of another kind that lets others in would go on doing so.
  if entries
    .iter()
    .any(|entry| !has_sid(*entry) && others_mask(*entry, user).is_some())
  {
    return Err(ErrorKind::Unsupported.into());
  }
  for entry in entries {
    // SAFETY: the entry lives as long as `security`, and nothing else reads it now. Its kind has a mask in this place.
    unsafe {
      (*entry).Header.AceFlags &= !(INHERITED_ACE as u8);
      if has_sid(entry) && !user.is_trusted(sid(entry)) {
        if (*entry).Mask & GENERIC_ALL != 0 {
          (*entry).Mask |= GENERIC_EXECUTE | GENERIC_READ;
        }
        (*entry).Mask &= !WRITE;
      }
    }
  }
  Ok(())
}

fn wide(text: &OsStr) -> Vec<u16> {
  text.encode_wide().chain([0]).collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  /// What a file of this user with no access list has. It points into the user, who has to live as long.
  fn without_list(user: &User) -> Security {
    Security {
      list: null_mut(),
      owner: user.sid(),
      _descriptor: Local(null_mut()),
    }
  }

  mod rights {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_lets_everyone_in_when_there_is_no_list() {
      let user = User::new().unwrap();
      let expected = Rights {
        is_own: true,
        is_read_by_others: true,
        is_written_by_others: true,
      };
      assert_eq!(super::super::rights(&without_list(&user), &user).unwrap(), expected);
    }
  }

  mod take_write {
    use pretty_assertions::assert_eq;
    use windows_sys::Win32::Security::GetSecurityDescriptorDacl;

    use super::*;

    /// The flags and the mask of the first entry.
    fn first(security: &Security) -> (u8, u32) {
      let entry = security.entries().unwrap().unwrap()[0];
      // SAFETY: the list lives as long as `security`, and its first entry has a mask.
      unsafe { ((*entry).Header.AceFlags, (*entry).Mask) }
    }

    /// A list where everyone may do everything, with this entry behind that one.
    fn security(entry: &str) -> Security {
      let descriptor = parse(&format!("D:(A;ID;FA;;;WD){entry}")).unwrap();
      let (mut has_list, mut list, mut is_default) = (0, null_mut(), 0);
      // SAFETY: the descriptor lives as long as the list, and each pointer is to a variable that outlives the call.
      ok(unsafe { GetSecurityDescriptorDacl(descriptor.0, &mut has_list, &mut list, &mut is_default) }).unwrap();
      Security {
        list,
        owner: null_mut(),
        _descriptor: descriptor,
      }
    }

    #[test]
    fn it_changes_nothing_when_there_is_an_entry_that_it_cannot_change() {
      let security = security("(OA;;CCDC;bf967aba-0de6-11d0-a285-00aa003049e2;;WD)");
      let before = first(&security);
      let error = take_write(&security, &User::new().unwrap()).unwrap_err();
      assert_eq!(error.kind(), ErrorKind::Unsupported);
      assert_eq!(first(&security), before);
    }

    #[test]
    fn it_refuses_a_file_without_a_list() {
      let user = User::new().unwrap();
      let error = take_write(&without_list(&user), &user).unwrap_err();
      assert_eq!(error.kind(), ErrorKind::PermissionDenied);
    }

    #[test]
    fn it_takes_the_right_to_write_beside_an_entry_that_denies() {
      let security = security("(OD;;CCDC;bf967aba-0de6-11d0-a285-00aa003049e2;;WD)");
      take_write(&security, &User::new().unwrap()).unwrap();
      let (flags, mask) = first(&security);
      assert_eq!((flags, mask & WRITE), (0, 0));
      assert!(mask & READ != 0);
    }
  }
  mod user {
    use super::*;

    mod is_trusted {
      use pretty_assertions::assert_eq;
      use windows_sys::Win32::Security::GetSecurityDescriptorOwner;

      use super::*;

      #[test]
      fn it_takes_this_user_and_those_who_can_do_everything() {
        let user = User::new().unwrap();
        assert!(user.is_trusted(user.sid()));
        // The system, its administrators, the two that stand for the owner, everyone, and the users of the computer.
        let cases = [
          ("SY", true),
          ("BA", true),
          ("CO", true),
          ("OW", true),
          ("WD", false),
          ("BU", false),
        ];
        for (name, expected) in cases {
          let descriptor = parse(&format!("O:{name}")).unwrap();
          let (mut owner, mut is_default) = (null_mut(), 0);
          // SAFETY: the descriptor lives as long as the owner, and each pointer is to a variable that outlives the call.
          ok(unsafe { GetSecurityDescriptorOwner(descriptor.0, &mut owner, &mut is_default) }).unwrap();
          assert_eq!(user.is_trusted(owner), expected, "{name}");
        }
      }
    }
  }
}
