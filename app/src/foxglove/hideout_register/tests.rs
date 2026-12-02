use super::*;
use hideout_contract::module::{Context, Kind, Module};
use std::cell::RefCell;
use std::collections::HashMap;

/// The registry in memory: `(key, name)` to value, counting writes.
#[derive(Default)]
struct FakeReg(RefCell<HashMap<(String, String), String>>, RefCell<u32>);

impl FakeReg {
    fn with(self, key: &str, name: &str, value: &str) -> Self {
        self.0
            .borrow_mut()
            .insert((key.into(), name.into()), value.into());
        self
    }
    fn value(&self, key: &str) -> Option<String> {
        self.0.borrow().get(&(key.into(), String::new())).cloned()
    }
    fn writes(&self) -> u32 {
        *self.1.borrow()
    }
}

impl Registry for FakeReg {
    fn get(&self, key: &str, name: &str) -> io::Result<Option<String>> {
        Ok(self.0.borrow().get(&(key.into(), name.into())).cloned())
    }
    fn set(&self, key: &str, name: &str, value: &str) -> io::Result<()> {
        *self.1.borrow_mut() += 1;
        self.0
            .borrow_mut()
            .insert((key.into(), name.into()), value.into());
        Ok(())
    }
}

/// The disk in memory, counting writes.
#[derive(Default)]
struct FakeDisk(RefCell<HashMap<PathBuf, String>>, RefCell<u32>);

impl FakeDisk {
    fn with(self, path: &str, text: &str) -> Self {
        self.0.borrow_mut().insert(path.into(), text.into());
        self
    }
    fn text(&self, path: &str) -> Option<String> {
        self.0.borrow().get(Path::new(path)).cloned()
    }
    fn writes(&self) -> u32 {
        *self.1.borrow()
    }
}

impl Files for FakeDisk {
    fn read(&self, path: &Path) -> Option<String> {
        self.0.borrow().get(path).cloned()
    }
    fn write(&self, path: &Path, text: &str) -> io::Result<()> {
        *self.1.borrow_mut() += 1;
        self.0.borrow_mut().insert(path.into(), text.into());
        Ok(())
    }
    fn is_file(&self, path: &Path) -> bool {
        self.0.borrow().contains_key(path)
    }
}

const EXE: &str = r"C:\Users\x\app-main\foxglove.exe";
const FOLDER: &str = r"C:\Users\x\app-main";
const MANIFEST: &str = r"C:\Users\x\app-main\module.toml";

fn run(reg: &FakeReg, disk: &FakeDisk) -> Outcome {
    register(Path::new(EXE), None, reg, disk).expect("no error")
}

#[test]
fn a_folder_build_writes_its_manifest_and_the_registration() {
    let (reg, disk) = (FakeReg::default(), FakeDisk::default());
    assert_eq!(run(&reg, &disk), Outcome::Registered);
    assert_eq!(reg.value(KEY).as_deref(), Some(FOLDER));
    let text = disk.text(MANIFEST).expect("manifest written");
    // What Hideout's Add reads: an adopted Foxglove whose program is this exe.
    let m = Module::parse(&text, &Context::default()).expect("parses");
    assert_eq!(m.id, "foxglove");
    assert_eq!(m.kind, Kind::Adopted);
    assert_eq!(
        m.run.as_ref().and_then(|r| r.first()).map(String::as_str),
        Some(EXE)
    );
    assert_eq!(m.version, env!("CARGO_PKG_VERSION"));
}

#[test]
fn the_manifest_is_the_one_the_msi_path_renders() {
    let (reg, disk) = (FakeReg::default(), FakeDisk::default());
    run(&reg, &disk);
    assert_eq!(
        disk.text(MANIFEST),
        Some(super::super::hub_link::manifest(EXE))
    );
}

#[test]
fn a_second_run_writes_nothing() {
    let (reg, disk) = (FakeReg::default(), FakeDisk::default());
    run(&reg, &disk);
    let (r, d) = (reg.writes(), disk.writes());
    assert_eq!(run(&reg, &disk), Outcome::Unchanged);
    assert_eq!((reg.writes(), disk.writes()), (r, d));
}

#[test]
fn a_new_version_rewrites_only_the_manifest() {
    let reg = FakeReg::default().with(KEY, "", FOLDER);
    let disk = FakeDisk::default().with(MANIFEST, "version = \"0.0.1\"");
    assert_eq!(run(&reg, &disk), Outcome::Registered);
    assert_eq!((reg.writes(), disk.writes()), (0, 1));
    assert_eq!(
        disk.text(MANIFEST),
        Some(super::super::hub_link::manifest(EXE))
    );
}

#[test]
fn the_registration_is_set_when_only_it_is_missing() {
    let reg = FakeReg::default();
    let disk = FakeDisk::default().with(MANIFEST, &super::super::hub_link::manifest(EXE));
    assert_eq!(run(&reg, &disk), Outcome::Registered);
    assert_eq!((reg.writes(), disk.writes()), (1, 0));
}

#[test]
fn a_dev_build_writes_nothing() {
    let (reg, disk) = (FakeReg::default(), FakeDisk::default());
    let got = register(Path::new(EXE), Some("a debug build"), &reg, &disk).unwrap();
    assert_eq!(got, Outcome::Skipped("a debug build"));
    assert_eq!((reg.writes(), disk.writes()), (0, 0));
}

#[test]
fn a_kept_copy_is_never_registered() {
    let (reg, disk) = (FakeReg::default(), FakeDisk::default());
    let kept = Path::new(r"C:\Users\x\app-main\foxglove-0bb44093.exe");
    let prev = Path::new(r"C:\Users\x\app-main\foxglove.prev.exe");
    for p in [kept, prev] {
        assert!(matches!(
            register(p, None, &reg, &disk).unwrap(),
            Outcome::Skipped(_)
        ));
    }
    assert_eq!((reg.writes(), disk.writes()), (0, 0));
}

#[test]
fn an_msi_install_is_left_to_its_own_record() {
    let reg = FakeReg::default().with(MSI_KEY, "App", r"C:\Users\x\app-main\");
    let disk = FakeDisk::default();
    assert!(matches!(run(&reg, &disk), Outcome::Skipped(_)));
    assert_eq!((reg.writes(), disk.writes()), (0, 0));
}

#[test]
fn an_msi_install_elsewhere_does_not_stop_a_folder_build() {
    let reg = FakeReg::default().with(
        MSI_KEY,
        "App",
        r"C:\Users\x\AppData\Local\Programs\Foxglove\",
    );
    assert_eq!(run(&reg, &FakeDisk::default()), Outcome::Registered);
}

#[test]
fn another_foxglove_that_is_still_there_keeps_the_registration() {
    let other = r"D:\other";
    let reg = FakeReg::default().with(KEY, "", other);
    let disk = FakeDisk::default().with(r"D:\other\foxglove.exe", "exe");
    assert_eq!(run(&reg, &disk), Outcome::KeptOther(other.into()));
    assert_eq!(reg.value(KEY).as_deref(), Some(other));
    assert_eq!((reg.writes(), disk.writes()), (0, 0));
}

#[test]
fn a_registration_whose_program_is_gone_is_taken_over() {
    let reg = FakeReg::default().with(KEY, "", r"D:\gone");
    assert_eq!(run(&reg, &FakeDisk::default()), Outcome::Registered);
    assert_eq!(reg.value(KEY).as_deref(), Some(FOLDER));
}

#[test]
fn a_failed_manifest_write_leaves_no_registration() {
    struct Broken;
    impl Files for Broken {
        fn read(&self, _: &Path) -> Option<String> {
            None
        }
        fn write(&self, _: &Path, _: &str) -> io::Result<()> {
            Err(io::Error::other("disk full"))
        }
        fn is_file(&self, _: &Path) -> bool {
            false
        }
    }
    let reg = FakeReg::default();
    assert!(register(Path::new(EXE), None, &reg, &Broken).is_err());
    assert_eq!(reg.value(KEY), None);
    assert!(describe(&register(Path::new(EXE), None, &reg, &Broken)).contains("couldn't"));
}

#[test]
fn the_log_lines_say_what_happened() {
    assert!(describe(&Ok(Outcome::Registered)).contains("Found card"));
    assert!(describe(&Ok(Outcome::KeptOther("D:\\o".into()))).contains("D:\\o"));
}

#[test]
fn the_step_is_part_of_startup_and_refuses_isolated_runs() {
    // In a test build the sandbox is always set, so `start` must write nothing: it would
    // otherwise touch the real HKCU key. (Windows only; elsewhere `start` does nothing.)
    #[cfg(windows)]
    assert!(super::super::autostart::isolated());
    start();
}
