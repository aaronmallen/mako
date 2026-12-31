//! The access list that macOS keeps beside the mode of a file or folder. It can let others in where the mode does not.

use std::{
  ffi::{CString, c_char, c_int, c_void},
  fs::File,
  io::{Error, ErrorKind, Result},
  os::{fd::AsRawFd, unix::ffi::OsStrExt},
  path::Path,
  ptr::null_mut,
};

use rustix::io::Errno;

/// Values from `sys/acl.h`.
const ALLOWED: c_int = 1;
const EXTENDED: c_int = 0x100;
const FIRST_ENTRY: c_int = 0;
const NEXT_ENTRY: c_int = -1;
const ONLY_INHERIT: c_int = 1 << 8;
/// The right to read a file, or to list a folder.
pub const READ: u64 = 1 << 1;
/// Each right that changes a file or a folder, what is in it, or who may do so.
pub const WRITE: u64 = 1 << 2 // Write to a file, or add one to a folder.
  | 1 << 4 // Delete.
  | 1 << 5 // Append to a file, or add a folder to a folder.
  | 1 << 6 // Delete what is in a folder.
  | 1 << 8 // Write attributes.
  | 1 << 10 // Write extended attributes.
  | 1 << 12 // Write the mode and this list.
  | 1 << 13; // Change the owner.

/// An entry that lets somebody other than this user in.
struct Entry {
  /// Whether it is only for what is made in the folder later, and not for the folder itself.
  is_for_new: bool,
  place: *mut c_void,
  rights: u64,
}

/// Memory of an access list that this program has to free.
struct Memory(*mut c_void);

impl Memory {
  /// The access list, or nothing when there is none.
  fn list(path: &Path) -> Result<Option<Self>> {
    let name = name(path)?;
    // SAFETY: the path ends with a zero.
    Self::new(unsafe { acl_get_file(name.as_ptr(), EXTENDED) })
  }

  /// Takes the list that the system just gave.
  fn new(list: *mut c_void) -> Result<Option<Self>> {
    if !list.is_null() {
      return Ok(Some(Self(list)));
    }
    let error = Error::last_os_error();
    // The caller knows that the file is there, so this says that it has no list, or that its file system keeps none.
    let has_none = [Errno::NOENT, Errno::NOTSUP, Errno::OPNOTSUPP]
      .iter()
      .any(|errno| error.raw_os_error() == Some(errno.raw_os_error()));
    if has_none { Ok(None) } else { Err(error) }
  }

  /// Each entry of this list that lets somebody other than this user in.
  fn others(&self) -> Result<Vec<Entry>> {
    let mut others = Vec::new();
    let (mut place, mut position) = (null_mut(), FIRST_ENTRY);
    // SAFETY: the list lives as long as `self`, each place is of an entry in it, and each pointer is to a variable that
    // outlives its call.
    unsafe {
      while acl_get_entry(self.0, position, &mut place) == 0 {
        position = NEXT_ENTRY;
        let (mut flags, mut kind, mut rights) = (null_mut(), 0, 0);
        ok(acl_get_tag_type(place, &mut kind))?;
        if kind != ALLOWED || is_this_user(place)? {
          continue;
        }
        ok(acl_get_permset_mask_np(place, &mut rights))?;
        ok(acl_get_flagset_np(place, &mut flags))?;
        others.push(Entry {
          is_for_new: acl_get_flag_np(flags, ONLY_INHERIT) == 1,
          place,
          rights,
        });
      }
    }
    Ok(others)
  }
}

impl Drop for Memory {
  fn drop(&mut self) {
    // SAFETY: the system gave this pointer as one to free with `acl_free`, and nothing else frees it.
    unsafe {
      acl_free(self.0);
    }
  }
}

unsafe extern "C" {
  fn acl_delete_entry(list: *mut c_void, entry: *mut c_void) -> c_int;
  fn acl_free(memory: *mut c_void) -> c_int;
  fn acl_get_entry(list: *mut c_void, position: c_int, entry: *mut *mut c_void) -> c_int;
  fn acl_get_fd_np(file: c_int, kind: c_int) -> *mut c_void;
  fn acl_get_file(path: *const c_char, kind: c_int) -> *mut c_void;
  fn acl_get_flag_np(flags: *mut c_void, flag: c_int) -> c_int;
  fn acl_get_flagset_np(entry: *mut c_void, flags: *mut *mut c_void) -> c_int;
  fn acl_get_permset_mask_np(entry: *mut c_void, rights: *mut u64) -> c_int;
  fn acl_get_qualifier(entry: *mut c_void) -> *mut c_void;
  fn acl_get_tag_type(entry: *mut c_void, kind: *mut c_int) -> c_int;
  fn acl_set_file(path: *const c_char, kind: c_int, list: *mut c_void) -> c_int;
  fn acl_set_permset_mask_np(entry: *mut c_void, rights: u64) -> c_int;
  fn mbr_uid_to_uuid(user: u32, id: *mut u8) -> c_int;
}

/// Leaves others at most these rights, here and on what is made in a folder later.
pub fn limit(path: &Path, kept: u64) -> Result<()> {
  let Some(list) = Memory::list(path)? else {
    return Ok(());
  };
  let mut is_changed = false;
  // It looks anew after each change, since that can move the other entries.
  while let Some(entry) = list.others()?.into_iter().find(|entry| entry.rights & !kept != 0) {
    // SAFETY: the entry is in the list, which has not changed since.
    ok(unsafe {
      match entry.rights & kept {
        0 => acl_delete_entry(list.0, entry.place),
        rights => acl_set_permset_mask_np(entry.place, rights),
      }
    })?;
    is_changed = true;
  }
  if is_changed {
    // SAFETY: the path ends with a zero, and the list outlives the call.
    ok(unsafe { acl_set_file(name(path)?.as_ptr(), EXTENDED, list.0) })?;
  }
  Ok(())
}

/// All that the list lets others do here. It does not look at what the list denies.
pub fn others(path: &Path) -> Result<u64> {
  rights_of_others(Memory::list(path)?)
}

/// Does as `others` for the file that is open.
pub fn others_open(file: &File) -> Result<u64> {
  // SAFETY: the file stays open during the call.
  rights_of_others(Memory::new(unsafe { acl_get_fd_np(file.as_raw_fd(), EXTENDED) })?)
}

/// Whether an entry is for the user of this program.
///
/// # Safety
///
/// The entry has to be in a list that still lives.
unsafe fn is_this_user(entry: *mut c_void) -> Result<bool> {
  let mut own = [0; 16];
  // SAFETY: an ID of a user has 16 bytes, and so has the one that the entry names.
  unsafe {
    let id = Memory(acl_get_qualifier(entry));
    if id.0.is_null() {
      return Err(Error::last_os_error());
    }
    match mbr_uid_to_uuid(rustix::process::geteuid().as_raw(), own.as_mut_ptr()) {
      0 => Ok(id.0.cast::<[u8; 16]>().read_unaligned() == own),
      code => Err(Error::from_raw_os_error(code)),
    }
  }
}

fn name(path: &Path) -> Result<CString> {
  CString::new(path.as_os_str().as_bytes()).map_err(|error| Error::new(ErrorKind::InvalidInput, error))
}

fn ok(result: c_int) -> Result<()> {
  if result == 0 {
    Ok(())
  } else {
    Err(Error::last_os_error())
  }
}

fn rights_of_others(list: Option<Memory>) -> Result<u64> {
  let Some(list) = list else {
    return Ok(0);
  };
  let entries = list.others()?;
  let here = entries.iter().filter(|entry| !entry.is_for_new);
  Ok(here.fold(0, |rights, entry| rights | entry.rights))
}
