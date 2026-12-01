// SPDX-License-Identifier: MIT
//! Every save of the list is a read, change and write under `inventory.lock` (#1553): a writer
//! opened earlier changes only what it meant to. Window-free; the "install" is a fake exe.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
#[cfg(windows)]
use std::time::{Duration, Instant};

use hideout_contract::ErrorId;
use hideout_registry::inventory::Inventory;
use hideout_registry::{Failure, Registry};

const NOW: &str = "2026-11-30T12:00:00Z";
const ID: &str = "vulpes";
/// An app added from a sideload folder: such an id has two labels.
const SERVICE_ID: &str = "example.service";

fn folder_of(name: &str) -> PathBuf {
    crate::scratch::temp_dir()
        .join("hideout-list-save-tests")
        .join(format!("{}-{name}", std::process::id()))
}

fn temp(name: &str) -> PathBuf {
    let dir = folder_of(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// (hub home, manifest folder) of an adopted app that asks for two permissions.
fn app(name: &str) -> (PathBuf, PathBuf) {
    let install = temp(&format!("{name}-install"));
    std::fs::write(install.join("hub.exe"), b"not a real exe").unwrap();
    let exe = install
        .join("hub.exe")
        .display()
        .to_string()
        .replace('\\', "/");
    let folder = temp(&format!("{name}-manifest"));
    std::fs::write(
        folder.join("module.toml"),
        format!(
            "id = \"{ID}\"\nname = \"Example AI\"\nversion = \"0.4.0\"\nkind = \"adopted\"\n\
             family = \"arete\"\nhub = \"1.0\"\nrun = ['{exe}']\napi = {{ arete = \"1.0\" }}\n\
             permissions = [\"hub.notify\", \"ui.window\"]\n"
        ),
    )
    .unwrap();
    (temp(&format!("{name}-home")), folder)
}

fn register(reg: &mut Registry, folder: &Path) -> Result<(), Failure> {
    reg.register_adopted(folder, NOW, &|_, _| Ok(())).map(drop)
}

fn allow_both(reg: &mut Registry) {
    let list = reg.permission_list(ID).unwrap();
    let all: Vec<String> = list.items.iter().map(|i| i.raw.clone()).collect();
    reg.approve_listed(ID, list.code(), &all, &[], NOW, "dialog", false)
        .unwrap();
}

fn on_disk(home: &Path) -> Inventory {
    Inventory::load(&home.join("inventory.json")).unwrap()
}

fn busy<T: std::fmt::Debug>(r: Result<T, Failure>) -> bool {
    matches!(r, Err(Failure::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock)
}

#[test]
fn a_turned_off_permission_stays_off_when_an_earlier_registry_registers_again() {
    let (home, folder) = app("revoke");
    let mut a = Registry::open(&home, false).unwrap();
    register(&mut a, &folder).unwrap();
    allow_both(&mut a);
    // Opened while both permissions are allowed.
    let mut b = Registry::open(&home, false).unwrap();
    assert_eq!(b.inventory.modules[ID].granted.len(), 2);
    a.revoke_items(ID, Some(&["hub.notify".to_string()]))
        .unwrap();

    register(&mut b, &folder).unwrap();

    let m = &on_disk(&home).modules[ID];
    assert_eq!(m.granted, ["ui.window"]);
    assert_eq!(m.declined_permissions, ["hub.notify"]);
    assert_eq!(&b.inventory.modules[ID], m);
}

/// Runs `change` on another registry between `reg`'s checks and its next save. Answers what
/// the file held once `change` was done.
fn meanwhile(
    reg: &mut Registry,
    home: &Path,
    change: impl FnOnce(&mut Registry) + Send + 'static,
) -> Arc<Mutex<Option<Inventory>>> {
    let saved = Arc::new(Mutex::new(None));
    let (home, out) = (home.to_path_buf(), saved.clone());
    reg.at_next_save(move || {
        change(&mut Registry::open(&home, false).unwrap());
        *out.lock().unwrap() = Some(on_disk(&home));
    });
    saved
}

#[test]
fn an_answer_to_a_list_that_changes_before_it_is_saved_is_refused() {
    type Change = fn(&mut Registry);
    let turned_off: Change = |r| drop(r.revoke_items(ID, None).unwrap());
    let removed: Change = |r| r.remove(ID).unwrap();
    for (name, change) in [("stale-off", turned_off), ("stale-gone", removed)] {
        let (home, folder) = app(name);
        let mut a = Registry::open(&home, false).unwrap();
        register(&mut a, &folder).unwrap();
        allow_both(&mut a);
        let mut b = Registry::open(&home, false).unwrap();
        let shown = b.permission_list(ID).unwrap();
        let all: Vec<String> = shown.items.iter().map(|i| i.raw.clone()).collect();
        let saved = meanwhile(&mut b, &home, change);

        let answered = b.approve_listed(ID, shown.code(), &all, &[], NOW, "dialog", false);

        let saved = saved.lock().unwrap().take().expect("the save was reached");
        match answered {
            Err(Failure::Check(e)) => assert_eq!(e.id, ErrorId::PermissionListChanged),
            Err(Failure::NotInstalled(_)) => assert!(saved.modules.is_empty()),
            other => panic!("{name}: {other:?}"),
        }
        assert_eq!(on_disk(&home), saved, "{name}");
    }
}

/// An adopted app allowed and then updated in place: its binding names the earlier file.
fn updated(name: &str) -> (PathBuf, Registry) {
    let (home, folder) = app(name);
    let mut reg = Registry::open(&home, false).unwrap();
    register(&mut reg, &folder).unwrap();
    allow_both(&mut reg);
    let program = on_disk(&home).modules[ID].bound.clone().unwrap().exe_path;
    std::fs::write(program, b"the next build").unwrap();
    (home, reg)
}

fn attest(reg: &mut Registry) -> Result<(), Failure> {
    reg.attest_update(ID, "0.5.0", "updater", NOW)
}

#[test]
fn an_attestation_of_a_build_recorded_meanwhile_is_answered_ok() {
    let (home, mut reg) = updated("attest-same");
    let saved = meanwhile(&mut reg, &home, |r| attest(r).unwrap());

    attest(&mut reg).unwrap();

    let saved = saved.lock().unwrap().take().expect("the save was reached");
    assert_eq!(on_disk(&home), saved);
    assert_eq!(reg.inventory.modules[ID], saved.modules[ID]);
    assert_eq!(saved.modules[ID].bound.as_ref().unwrap().attested.len(), 1);
}

#[test]
fn an_attestation_is_refused_when_the_binding_changed_to_anything_else_meanwhile() {
    type Change = fn(&mut hideout_registry::inventory::Installed);
    let void: Change = |m| m.bound.as_mut().unwrap().void = true;
    let another_build: Change = |m| m.bound.as_mut().unwrap().exe_sha256 = "0".repeat(64);
    let another_file: Change = |m| m.bound.as_mut().unwrap().exe_path.push('x');
    let unbound: Change = |m| m.bound = None;
    // The very build, on a binding that is void.
    let void_same: Change = |m| {
        let b = m.bound.as_mut().unwrap();
        b.exe_sha256 = foxglove_plugin_trust::sha256_hex(b"the next build");
        b.void = true;
    };
    for (name, change) in [
        ("attest-void", void),
        ("attest-build", another_build),
        ("attest-file", another_file),
        ("attest-unbound", unbound),
        ("attest-void-same", void_same),
    ] {
        let (home, mut reg) = updated(name);
        let list = home.join("inventory.json");
        let saved = meanwhile(&mut reg, &home, move |_| {
            Inventory::update(&list, |inv| change(inv.modules.get_mut(ID).unwrap())).unwrap();
        });

        assert!(attest(&mut reg).is_err(), "{name}");

        let saved = saved.lock().unwrap().take().expect("the save was reached");
        assert_eq!(on_disk(&home), saved, "{name}");
    }
}

/// A folder `kind` of app is added from, with its own program, asking for two permissions.
fn source(name: &str, kind: &str) -> PathBuf {
    if kind == "adopted" {
        return app(name).1;
    }
    let folder = temp(&format!("{name}-src"));
    std::fs::write(folder.join("a.exe"), b"not a real exe").unwrap();
    let manifest = format!(
        r#"id = "{SERVICE_ID}"
name = "Example"
version = "0.4.0"
kind = "service"
family = "third-party"
hub = "1.0"
visibility = "private"
run = ['a.exe']
permissions = ["hub.notify", "ui.window"]
"#
    );
    std::fs::write(folder.join("module.toml"), manifest).unwrap();
    folder
}

fn add(
    reg: &mut Registry,
    kind: &str,
    folder: &Path,
    set_aside: &dyn Fn(&str, &str) -> Result<(), String>,
) -> Result<(), Failure> {
    if kind == "adopted" {
        reg.register_adopted(folder, NOW, set_aside).map(drop)
    } else {
        reg.install(folder, NOW, set_aside).map(drop)
    }
}

/// Adds another program under the id of an added app of `kind`, running `change` on the saved
/// list at call `at` (from 0) of the two that set the earlier secrets aside: the first comes
/// before the new addition is saved, the second before the app is. Answers what the add said,
/// the home, and the list as `change` left it.
fn add_over(
    name: &str,
    kind: &str,
    at: u32,
    change: impl Fn(&mut Inventory, &str),
) -> (Result<(), Failure>, PathBuf, Inventory) {
    let id = id_of(kind);
    let home = temp(&format!("{name}-over-home"));
    let first = source(&format!("{name}-first"), kind);
    let second = source(&format!("{name}-second"), kind);
    let mut reg = Registry::open(&home, true).unwrap();
    add(&mut reg, kind, &first, &|_, _| Ok(())).unwrap();
    let list = home.join("inventory.json");
    let calls = Cell::new(0);
    let saved = Mutex::new(None);

    let answered = add(&mut reg, kind, &second, &|_, _| {
        if calls.replace(calls.get() + 1) == at {
            let changed = Inventory::update(&list, |inv| change(inv, id)).unwrap();
            *saved.lock().unwrap() = Some(changed);
        }
        Ok(())
    });

    let saved = saved.lock().unwrap().take().expect("the call was reached");
    (answered, home, saved)
}

/// Another writer's changes that make the record another one: removed, or added again.
type Replacement = fn(&mut Inventory, &str);

fn replacements() -> [(&'static str, Replacement); 2] {
    [
        ("gone", |inv, id| drop(inv.modules.remove(id))),
        ("again", |inv, id| {
            inv.modules.get_mut(id).unwrap().addition = Some("another".into())
        }),
    ]
}

fn id_of(kind: &str) -> &'static str {
    if kind == "adopted" {
        ID
    } else {
        SERVICE_ID
    }
}

#[test]
fn a_record_replaced_before_the_new_addition_is_saved_stops_the_add() {
    for kind in ["adopted", "service"] {
        for (how, change) in replacements() {
            let name = format!("early-{kind}-{how}");
            let (answered, home, saved) = add_over(&name, kind, 0, change);
            assert!(
                matches!(answered, Err(Failure::SecretsAsideNotSaved(_))),
                "{name}: {answered:?}"
            );
            assert_eq!(on_disk(&home), saved, "{name}");
        }
    }
}

#[test]
fn a_record_replaced_before_the_app_is_saved_stops_the_add() {
    for kind in ["adopted", "service"] {
        for (how, change) in replacements() {
            let name = format!("late-{kind}-{how}");
            let (answered, home, saved) = add_over(&name, kind, 1, change);
            assert!(busy(answered), "{name}");
            assert_eq!(on_disk(&home), saved, "{name}");
        }
    }
}

#[test]
fn what_changes_on_the_record_during_an_add_is_carried_from_it_at_the_save() {
    for kind in ["adopted", "service"] {
        for at in [0, 1] {
            let name = format!("carried-{kind}-{at}");
            let (answered, home, _) = add_over(&name, kind, at, |inv, id| {
                let m = inv.modules.get_mut(id).unwrap();
                m.pending_permissions.retain(|p| p != "hub.notify");
                m.declined_permissions = vec!["hub.notify".into()];
            });
            answered.unwrap();
            let m = &on_disk(&home).modules[id_of(kind)];
            assert_eq!(m.declined_permissions, ["hub.notify"], "{name}");
            assert!(!m.granted.contains(&"hub.notify".into()), "{name}");
        }
    }
}

#[test]
fn an_app_one_registry_removed_is_not_written_back_by_another() {
    let (home, folder) = app("gone");
    let mut a = Registry::open(&home, false).unwrap();
    register(&mut a, &folder).unwrap();
    allow_both(&mut a);
    let mut b = Registry::open(&home, false).unwrap();
    a.remove(ID).unwrap();

    assert!(b.revoke_items(ID, None).is_err());
    assert!(b.stop_keeping(ID).is_err());
    assert!(on_disk(&home).modules.is_empty());
}

#[test]
fn while_the_list_is_held_a_writer_is_told_it_is_busy_and_writes_nothing() {
    let (home, folder) = app("busy");
    let mut reg = Registry::open(&home, false).unwrap();
    register(&mut reg, &folder).unwrap();
    allow_both(&mut reg);
    let before = on_disk(&home);

    let held = Inventory::hold(&home.join("inventory.json")).unwrap();
    assert!(busy(register(&mut reg, &folder)));
    assert!(busy(reg.revoke_items(ID, None)));
    assert!(busy(reg.remove(ID)));
    assert_eq!(on_disk(&home), before);
    drop(held);

    reg.revoke_items(ID, Some(&["hub.notify".to_string()]))
        .unwrap();
    assert_eq!(on_disk(&home).modules[ID].granted, ["ui.window"]);
}

/// What a holder writes into `inventory.lock`. A file saying this and open for writing nowhere
/// is deleted by the next writer, so what these bytes promise must not change.
const HELD_OPEN: &[u8] = b"hideout-lock-v1: held while open\n";
/// Set for the other process of the tests below: the hub folder whose list it holds.
const HOLD_IN: &str = "HIDEOUT_TEST_HOLD_LIST_IN";
const HOLDING: &str = "the list is held";

/// Removes, when dropped, what [`temp`] or [`app`] made for this name. It comes first in its
/// test, so that whatever has a file there open is closed before.
struct Removes(String);

impl Drop for Removes {
    fn drop(&mut self) {
        for part in ["", "-install", "-manifest", "-home"] {
            let _ = std::fs::remove_dir_all(folder_of(&format!("{}{part}", self.0)));
        }
    }
}

/// Whether a writer can't have the list under `home` now.
fn held(home: &Path) -> bool {
    Inventory::hold(&home.join("inventory.json"))
        .is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
}

/// Not a test by itself: with [`HOLD_IN`] set, as [`holder`] starts it, it holds the list there,
/// says so and waits to be stopped.
#[test]
fn another_process_that_holds_the_list() {
    let Some(home) = std::env::var_os(HOLD_IN) else {
        return;
    };
    let _held = Inventory::hold(&Path::new(&home).join("inventory.json")).unwrap();
    println!("{HOLDING}");
    // Until stopped, or until the test that started this process is gone.
    let _ = std::io::Read::read(&mut std::io::stdin(), &mut [0]);
}

/// Another process, without a window, that holds the list under `home` when this answers.
#[cfg(windows)]
fn holder(home: &Path) -> std::process::Child {
    use std::io::BufRead;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "another_process_that_holds_the_list",
            "--nocapture",
        ])
        .env(HOLD_IN, home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .unwrap();
    let said = std::io::BufReader::new(child.stdout.take().unwrap())
        .lines()
        .any(|line| line.unwrap().contains(HOLDING));
    assert!(said, "the other process holds nothing");
    child
}

/// Waits, for a bounded time, until nothing is under `path`: something else that has a deleted
/// file open (a virus scan) can keep its name until it closes it.
#[cfg(windows)]
fn gone_soon(path: &Path) {
    let until = Instant::now() + Duration::from_secs(30);
    while !std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        assert!(Instant::now() < until, "{} is still there", path.display());
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(windows)]
#[test]
fn a_hold_of_a_stopped_process_blocks_no_later_save() {
    let _removes = Removes("stopped".into());
    let (home, folder) = app("stopped");
    let mut reg = Registry::open(&home, false).unwrap();
    register(&mut reg, &folder).unwrap();
    allow_both(&mut reg);
    let lock = home.join("inventory.lock");
    let mut other = holder(&home);
    let off = ["hub.notify".to_string()];
    // While that process runs, its hold stands.
    assert!(busy(reg.revoke_items(ID, Some(&off))));
    assert!(lock.exists());

    // Stopped with no chance to release anything.
    other.kill().unwrap();
    other.wait().unwrap();

    // The system deletes the file, with no writer asking for the list.
    gone_soon(&lock);
    reg.revoke_items(ID, Some(&off)).unwrap();
    assert_eq!(on_disk(&home).modules[ID].granted, ["ui.window"]);
}

#[cfg(windows)]
#[test]
fn a_stopped_holders_file_that_is_open_elsewhere_answers_busy_at_worst() {
    let _removes = Removes("stopped-open".into());
    let (home, folder) = app("stopped-open");
    let mut reg = Registry::open(&home, false).unwrap();
    register(&mut reg, &folder).unwrap();
    allow_both(&mut reg);
    let lock = home.join("inventory.lock");
    let mut other = holder(&home);
    // As a virus scan would.
    let reader = std::fs::File::open(&lock).unwrap();
    other.kill().unwrap();
    other.wait().unwrap();
    let off = ["hub.notify".to_string()];

    if let Err(e) = reg.revoke_items(ID, Some(&off)) {
        assert!(busy::<()>(Err(e)));
    }
    drop(reader);
    gone_soon(&lock);
    reg.revoke_items(ID, Some(&off)).unwrap();
    assert_eq!(on_disk(&home).modules[ID].granted, ["ui.window"]);
}

/// Windows answers "access denied" for the name of a file that is deleted and still open; a
/// writer must be told the list is busy.
#[cfg(windows)]
#[test]
fn a_hold_file_that_is_still_being_deleted_answers_busy() {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::GENERIC_WRITE;
    use windows_sys::Win32::Storage::FileSystem::{
        FileDispositionInfo, SetFileInformationByHandle, DELETE, FILE_DISPOSITION_INFO,
    };

    let _removes = Removes("being-deleted".into());
    let (home, folder) = app("being-deleted");
    let mut reg = Registry::open(&home, false).unwrap();
    register(&mut reg, &folder).unwrap();
    allow_both(&mut reg);
    let going = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .access_mode(GENERIC_WRITE | DELETE)
        .open(home.join("inventory.lock"))
        .unwrap();
    // The kind of delete that keeps the name until the file's last handle is closed.
    let delete = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: an open handle, and the struct this information class takes with its size.
    let marked = unsafe {
        SetFileInformationByHandle(
            going.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_ref(&delete).cast(),
            std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    assert!(marked != 0, "{}", std::io::Error::last_os_error());
    let off = ["hub.notify".to_string()];

    assert!(busy(reg.revoke_items(ID, Some(&off))));

    drop(going);
    reg.revoke_items(ID, Some(&off)).unwrap();
    assert_eq!(on_disk(&home).modules[ID].granted, ["ui.window"]);
}

/// A folder this user may not add files to is no held list: the system's own error comes back.
#[cfg(windows)]
#[test]
fn a_folder_that_refuses_new_files_is_not_called_busy() {
    use std::os::windows::process::CommandExt;

    let _removes = Removes("refuses".into());
    let home = temp("refuses");
    // Everyone (S-1-1-0), on this test's own folder.
    let icacls = |args: &[&str]| {
        let done = std::process::Command::new("icacls")
            .creation_flags(0x0800_0000)
            .arg(&home)
            .args(args)
            .output()
            .unwrap();
        assert!(done.status.success(), "icacls failed");
    };
    icacls(&["/deny", "*S-1-1-0:(WD)"]);
    let answer = Inventory::hold(&home.join("inventory.json")).map(drop);
    icacls(&["/remove:d", "*S-1-1-0"]);

    assert_eq!(
        answer.unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
}

#[cfg(windows)]
#[test]
fn a_left_hold_file_that_something_else_is_reading_is_cleared_at_once() {
    let _removes = Removes("left-read".into());
    let home = temp("left-read");
    let lock = home.join("inventory.lock");
    std::fs::write(&lock, HELD_OPEN).unwrap();
    let reader = std::fs::File::open(&lock).unwrap();

    let _held = Inventory::hold(&home.join("inventory.json")).unwrap();

    drop(reader);
}

/// Gives `file` a reparse point of a made-up kind, which takes no admin rights.
#[cfg(windows)]
fn make_reparse_point(file: &Path) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Ioctl::FSCTL_SET_REPARSE_POINT;
    use windows_sys::Win32::System::IO::DeviceIoControl;

    // REPARSE_GUID_DATA_BUFFER: a tag that is not Microsoft's, the data's length, a reserved
    // word, a GUID and the data.
    let mut buffer = Vec::new();
    buffer.extend_from_slice(&0x1553_u32.to_le_bytes());
    buffer.extend_from_slice(&1_u16.to_le_bytes());
    buffer.extend_from_slice(&0_u16.to_le_bytes());
    buffer.extend_from_slice(&[0x53; 16]);
    buffer.push(0);
    let open = std::fs::OpenOptions::new().write(true).open(file).unwrap();
    let mut returned = 0;
    // SAFETY: an open handle, an input buffer with its length, and no output buffer.
    let done = unsafe {
        DeviceIoControl(
            open.as_raw_handle(),
            FSCTL_SET_REPARSE_POINT,
            buffer.as_ptr().cast(),
            buffer.len() as u32,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    assert!(done != 0, "{}", std::io::Error::last_os_error());
}

#[cfg(windows)]
#[test]
fn only_an_ordinary_file_is_taken_for_a_left_hold_file() {
    let _removes = Removes("not-ordinary".into());
    let home = temp("not-ordinary");
    let lock = home.join("inventory.lock");
    std::fs::write(&lock, HELD_OPEN).unwrap();
    make_reparse_point(&lock);
    assert!(held(&home));
    assert!(std::fs::symlink_metadata(&lock).is_ok());

    std::fs::remove_file(&lock).unwrap();
    std::fs::create_dir(&lock).unwrap();
    assert!(held(&home));
    assert!(lock.is_dir());
}

/// Making a link takes admin rights or developer mode: without either this checks nothing.
#[cfg(windows)]
#[test]
fn a_link_under_the_hold_files_name_is_not_followed() {
    use std::os::windows::fs::symlink_file;
    /// ERROR_PRIVILEGE_NOT_HELD.
    const NOT_ALLOWED: i32 = 1314;

    let _removes = Removes("link".into());
    let home = temp("link");
    let lock = home.join("inventory.lock");
    let target = home.join("elsewhere");
    std::fs::write(&target, HELD_OPEN).unwrap();
    match symlink_file(&target, &lock) {
        Err(e) if e.raw_os_error() == Some(NOT_ALLOWED) => {
            println!("not checked: this user may not make links");
            return;
        }
        made => made.unwrap(),
    }
    assert!(held(&home));
    assert_eq!(std::fs::read(&target).unwrap(), HELD_OPEN);
    assert!(std::fs::symlink_metadata(&lock).is_ok());

    // One that leads nowhere: nothing is made there.
    std::fs::remove_file(&target).unwrap();
    assert!(held(&home));
    assert!(!target.exists());
}

#[cfg(windows)]
#[test]
fn a_hold_file_still_there_after_the_pc_stopped_blocks_no_later_save() {
    let _removes = Removes("pc-stopped".into());
    let (home, folder) = app("pc-stopped");
    let mut reg = Registry::open(&home, false).unwrap();
    register(&mut reg, &folder).unwrap();
    allow_both(&mut reg);
    let lock = home.join("inventory.lock");
    // The system never got to delete it: the file is there and nobody has it open.
    std::fs::write(&lock, HELD_OPEN).unwrap();

    reg.revoke_items(ID, Some(&["hub.notify".to_string()]))
        .unwrap();

    assert_eq!(on_disk(&home).modules[ID].granted, ["ui.window"]);
    assert!(!lock.exists());
}

#[test]
fn a_hold_file_that_may_be_in_use_is_left_alone() {
    let _removes = Removes("in-use".into());
    let home = temp("in-use");
    let lock = home.join("inventory.lock");
    // An earlier Hideout writes nothing into its file and doesn't keep it open; the others are
    // not the text a holder writes.
    let longer = [HELD_OPEN, b"more"].concat();
    let part = &HELD_OPEN[..HELD_OPEN.len() - 1];
    for text in [&b""[..], part, &longer, b"hideout-lock-v2\n"] {
        std::fs::write(&lock, text).unwrap();
        assert!(held(&home), "{text:?}");
        assert_eq!(std::fs::read(&lock).unwrap(), text);
    }
    // The text, in a file somebody has open for writing.
    std::fs::write(&lock, HELD_OPEN).unwrap();
    let open = std::fs::OpenOptions::new().write(true).open(&lock).unwrap();
    assert!(held(&home));
    assert!(lock.exists());
    drop(open);
}

#[test]
fn a_hold_excludes_every_other_writer_until_it_is_dropped() {
    let _removes = Removes("excludes".into());
    let home = temp("excludes");
    let lock = home.join("inventory.lock");
    let hold = Inventory::hold(&home.join("inventory.json")).unwrap();
    assert!(held(&home));
    // An earlier Hideout takes the list by creating this file.
    let earlier = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&lock);
    assert_eq!(
        earlier.unwrap_err().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    assert!(lock.exists());
    drop(hold);
    assert!(!lock.exists());
}

#[cfg(windows)]
#[test]
fn writers_that_find_a_left_hold_file_together_never_both_hold_the_list() {
    for round in 0..20 {
        let name = format!("together-{round}");
        let _removes = Removes(name.clone());
        let home = temp(&name);
        std::fs::write(home.join("inventory.lock"), HELD_OPEN).unwrap();
        let list = home.join("inventory.json");
        let start = std::sync::Barrier::new(4);
        // Every hold taken is kept until all have tried.
        let answers: Vec<_> = std::thread::scope(|s| {
            let writers: Vec<_> = (0..4)
                .map(|_| {
                    s.spawn(|| {
                        start.wait();
                        Inventory::hold(&list)
                    })
                })
                .collect();
            writers.into_iter().map(|w| w.join().unwrap()).collect()
        });
        let holds = answers.iter().filter(|a| a.is_ok()).count();
        assert!(holds <= 1, "round {round}: {holds} holds");
        for e in answers.iter().filter_map(|a| a.as_ref().err()) {
            assert_eq!(e.kind(), std::io::ErrorKind::WouldBlock, "{e}");
        }
    }
}

/// What must hold: the record file of a replaced version goes only once the saved list no
/// longer names that version, and while the list is still held.
#[cfg(windows)]
#[test]
fn a_replaced_versions_record_file_is_deleted_while_the_list_is_held() {
    use std::os::windows::fs::OpenOptionsExt;

    let _removes = Removes("replaced".into());
    let (home, folder) = app("replaced");
    let mut reg = Registry::open(&home, false).unwrap();
    register(&mut reg, &folder).unwrap();
    let manifest = folder.join("module.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(&manifest, text.replace("0.4.0", "0.5.0")).unwrap();
    let old = reg.module_dir(ID, "0.4.0").join("module.toml");

    // A list that can be read but not replaced: the save fails and the record file stays.
    let unreplaceable = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(home.join("inventory.json"))
        .unwrap();
    assert!(register(&mut reg, &folder).is_err());
    assert!(old.is_file());
    drop(unreplaceable);

    let seen = Arc::new(Mutex::new(None));
    let (at, file, out) = (home.clone(), old.clone(), seen.clone());
    reg.at_next_release(move || {
        let named = on_disk(&at).modules[ID].version.clone();
        *out.lock().unwrap() = Some((named, file.exists(), held(&at)));
    });
    register(&mut reg, &folder).unwrap();

    assert_eq!(
        seen.lock().unwrap().take(),
        Some(("0.5.0".to_string(), false, true))
    );
}

#[test]
fn a_removal_is_asked_about_the_record_on_disk() {
    let (home, folder) = app("meant");
    let mut a = Registry::open(&home, false).unwrap();
    register(&mut a, &folder).unwrap();
    let mut b = Registry::open(&home, false).unwrap();
    allow_both(&mut a);

    assert!(!b
        .remove_if(ID, |m| {
            assert_eq!(m.granted.len(), 2);
            false
        })
        .unwrap());
    assert!(on_disk(&home).modules.contains_key(ID));
    assert!(b.module_dir(ID, "0.4.0").join("module.toml").is_file());
    assert!(b.remove_if(ID, |_| true).unwrap());
    assert!(on_disk(&home).modules.is_empty());
}
