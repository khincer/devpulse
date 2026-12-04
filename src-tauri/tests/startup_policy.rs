#[allow(
    dead_code,
    reason = "only pure policy is exercised by this integration test"
)]
#[path = "../src/startup.rs"]
mod startup;

use startup::policy::{
    StartupRegistration, WindowsRunEntry, read_state, run_command, set_registration,
    verify_install_executable,
};
use startup::{StartupError, StartupState, opens_main_window};
use std::{
    cell::{Cell, RefCell},
    ffi::{OsStr, OsString},
};

#[derive(Default)]
struct Registration {
    entry: RefCell<Option<WindowsRunEntry>>,
    writes: Cell<u32>,
    fail: Cell<bool>,
}

impl StartupRegistration for Registration {
    fn read(&self) -> Result<Option<WindowsRunEntry>, StartupError> {
        Ok(self.entry.borrow().clone())
    }

    fn write(&self, command: &OsStr) -> Result<(), StartupError> {
        self.writes.set(self.writes.get() + 1);
        if self.fail.get() {
            return Err(StartupError::OperationFailed);
        }
        *self.entry.borrow_mut() = Some(WindowsRunEntry::Command(command.to_owned()));
        Ok(())
    }

    fn delete(&self, _command: &OsStr) -> Result<(), StartupError> {
        self.writes.set(self.writes.get() + 1);
        if self.fail.get() {
            return Err(StartupError::OperationFailed);
        }
        *self.entry.borrow_mut() = None;
        Ok(())
    }
}

const COMMAND: &str = r#""C:\A path with spaces\devpulse-desktop.exe" --startup"#;

#[test]
fn registration_is_opt_in_and_reversible() {
    let registry = Registration::default();
    let command = Some(OsStr::new(COMMAND));
    assert_eq!(
        read_state(command, &registry),
        Ok(StartupState {
            available: true,
            enabled: false
        })
    );
    assert_eq!(registry.writes.get(), 0);

    assert!(set_registration(command, &registry, true).unwrap().enabled);
    assert_eq!(
        *registry.entry.borrow(),
        Some(WindowsRunEntry::Command(OsString::from(COMMAND)))
    );
    assert!(set_registration(command, &registry, true).unwrap().enabled);
    assert!(!set_registration(command, &registry, false).unwrap().enabled);
    assert!(!set_registration(command, &registry, false).unwrap().enabled);
    assert_eq!(registry.writes.get(), 2);
}

#[test]
fn unavailable_or_failed_writes_do_not_report_success() {
    let registry = Registration::default();
    let command = Some(OsStr::new(COMMAND));
    assert_eq!(
        set_registration(None, &registry, true),
        Err(StartupError::Unavailable)
    );
    assert_eq!(registry.writes.get(), 0);
    assert!(!read_state(None, &registry).unwrap().available);

    set_registration(command, &registry, true).unwrap();
    registry.fail.set(true);
    assert_eq!(
        set_registration(command, &registry, false),
        Err(StartupError::OperationFailed)
    );
    assert!(read_state(command, &registry).unwrap().enabled);
}

#[test]
fn unrelated_startup_entries_cannot_be_overwritten_or_deleted() {
    let command = Some(OsStr::new(COMMAND));
    for entry in [
        WindowsRunEntry::Command(OsString::from("other.exe")),
        WindowsRunEntry::Other,
    ] {
        let registry = Registration {
            entry: RefCell::new(Some(entry.clone())),
            ..Registration::default()
        };
        assert_eq!(
            read_state(command, &registry),
            Err(StartupError::RegistrationConflict)
        );
        assert_eq!(
            set_registration(command, &registry, false),
            Err(StartupError::RegistrationConflict)
        );
        assert_eq!(
            set_registration(command, &registry, true),
            Err(StartupError::RegistrationConflict)
        );
        assert_eq!(*registry.entry.borrow(), Some(entry));
        assert_eq!(registry.writes.get(), 0);
    }
}

#[test]
fn installation_evidence_must_match_the_release_executable() {
    let temp = tempfile::tempdir().unwrap();
    let installed = temp.path().join("A custom Devpulse install");
    std::fs::create_dir(&installed).unwrap();
    let exe = installed.join("devpulse-desktop.exe");
    let portable = temp.path().join("devpulse-desktop.exe");
    std::fs::write(&exe, []).unwrap();
    std::fs::write(&portable, []).unwrap();
    let registry_location = format!("\"{}\"", installed.display());
    let expected_name = "devpulse-desktop.exe";

    assert_eq!(
        verify_install_executable(true, &exe, &registry_location, expected_name),
        Some(exe.clone())
    );
    assert!(verify_install_executable(false, &exe, &registry_location, expected_name).is_none());
    assert!(
        verify_install_executable(true, &portable, &registry_location, expected_name).is_none()
    );
    assert!(
        verify_install_executable(
            true,
            &portable,
            &registry_location,
            "../devpulse-desktop.exe"
        )
        .is_none()
    );
    assert!(
        verify_install_executable(true, &exe, "A custom Devpulse install", expected_name).is_none()
    );
    assert_eq!(
        run_command(&exe),
        Some(OsString::from(format!("\"{}\" --startup", exe.display())))
    );
    assert!(run_command(&temp.path().join("x".repeat(260))).is_none());
}

#[test]
fn startup_argv_does_not_open_the_first_or_existing_window() {
    assert!(opens_main_window(["Devpulse.exe"]));
    assert!(!opens_main_window(["Devpulse.exe", "--startup"]));
    assert!(opens_main_window(["Devpulse.exe", "--startup-test"]));
    assert!(opens_main_window(["--startup"]));
}
