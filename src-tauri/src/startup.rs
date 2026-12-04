use std::ffi::OsStr;

pub(crate) const STARTUP_ARG: &str = "--startup";

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, specta::Type)]
pub(crate) struct StartupState {
    pub(crate) available: bool,
    pub(crate) enabled: bool,
}

impl StartupState {
    fn unavailable() -> Self {
        Self {
            available: false,
            enabled: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, specta::Type)]
#[cfg_attr(
    not(any(test, windows)),
    allow(dead_code, reason = "part of the IPC contract on unsupported builds")
)]
pub(crate) enum StartupError {
    #[serde(rename = "startup_unavailable")]
    Unavailable,
    #[serde(rename = "startup_operation_failed")]
    OperationFailed,
    #[serde(rename = "startup_registration_conflict")]
    RegistrationConflict,
}

pub(crate) fn opens_main_window(args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> bool {
    !args
        .into_iter()
        .skip(1)
        .any(|arg| arg.as_ref() == STARTUP_ARG)
}

#[cfg(any(test, windows))]
#[cfg_attr(
    all(test, not(windows)),
    allow(
        dead_code,
        reason = "exercised by the startup policy integration target"
    )
)]
pub(crate) mod policy {
    use super::{STARTUP_ARG, StartupError, StartupState};
    use std::{
        ffi::{OsStr, OsString},
        path::{Path, PathBuf},
    };

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(crate) enum WindowsRunEntry {
        Command(OsString),
        Other,
    }

    pub(crate) trait StartupRegistration {
        fn read(&self) -> Result<Option<WindowsRunEntry>, StartupError>;
        fn write(&self, command: &OsStr) -> Result<(), StartupError>;
        fn delete(&self, command: &OsStr) -> Result<(), StartupError>;
    }

    pub(crate) fn is_owned(
        entry: Option<WindowsRunEntry>,
        command: &OsStr,
    ) -> Result<bool, StartupError> {
        match entry {
            None => Ok(false),
            Some(WindowsRunEntry::Command(existing)) if existing == command => Ok(true),
            Some(_) => Err(StartupError::RegistrationConflict),
        }
    }

    pub(crate) fn read_state(
        command: Option<&OsStr>,
        registration: &impl StartupRegistration,
    ) -> Result<StartupState, StartupError> {
        let Some(command) = command else {
            return Ok(StartupState::unavailable());
        };
        Ok(StartupState {
            available: true,
            enabled: is_owned(registration.read()?, command)?,
        })
    }

    pub(crate) fn set_registration(
        command: Option<&OsStr>,
        registration: &impl StartupRegistration,
        enabled: bool,
    ) -> Result<StartupState, StartupError> {
        let command = command.ok_or(StartupError::Unavailable)?;
        let state = read_state(Some(command), registration)?;
        if state.enabled == enabled {
            return Ok(state);
        }
        if enabled {
            registration.write(command)?;
        } else {
            registration.delete(command)?;
        }
        let verified = read_state(Some(command), registration)?;
        if verified.enabled == enabled {
            Ok(verified)
        } else {
            Err(StartupError::OperationFailed)
        }
    }

    pub(crate) fn verify_install_executable(
        release_build: bool,
        executable: &Path,
        install_location: &str,
        main_binary_name: &str,
    ) -> Option<PathBuf> {
        const MAIN_BINARY_NAME: &str = "devpulse-desktop.exe";

        if !release_build || !main_binary_name.eq_ignore_ascii_case(MAIN_BINARY_NAME) {
            return None;
        }
        let install = Path::new(
            install_location
                .strip_prefix('"')
                .and_then(|path| path.strip_suffix('"'))
                .unwrap_or(install_location),
        );
        if !install.is_absolute() {
            return None;
        }
        let registered_executable = install.join(main_binary_name);
        let canonical_install = install.canonicalize().ok()?;
        let actual = executable.canonicalize().ok()?;
        let expected = registered_executable.canonicalize().ok()?;
        (expected.parent() == Some(&canonical_install) && actual == expected && actual.is_file())
            .then_some(registered_executable)
    }

    pub(crate) fn run_command(executable: &Path) -> Option<OsString> {
        let encoded = executable.as_os_str().to_string_lossy();
        if !executable.is_absolute() || encoded.contains(['"', '\0']) {
            return None;
        }
        // Windows permits at most 260 characters for this Run command.
        if encoded.encode_utf16().count() + 3 + STARTUP_ARG.len() > 260 {
            return None;
        }
        let mut command = OsString::from("\"");
        command.push(executable);
        command.push("\" ");
        command.push(STARTUP_ARG);
        Some(command)
    }
}

#[cfg(windows)]
mod windows {
    use super::StartupError;
    use super::policy::{
        StartupRegistration, WindowsRunEntry, is_owned, run_command, verify_install_executable,
    };
    use std::{
        ffi::{OsStr, OsString},
        io,
    };
    use winreg::{
        RegKey,
        enums::{HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ},
        types::{FromRegValue, ToRegValue},
    };

    // The NSIS uninstaller removes the Run value by product name.
    const PRODUCT_NAME: &str = "Devpulse";
    const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Devpulse";
    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    pub(super) fn expected_command() -> Option<OsString> {
        if cfg!(debug_assertions) {
            return None;
        }
        let executable = std::env::current_exe().ok()?;
        let key = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(UNINSTALL_KEY)
            .ok()?;
        let location: String = key.get_value("InstallLocation").ok()?;
        let binary_name: String = key.get_value("MainBinaryName").ok()?;
        let installed = verify_install_executable(true, &executable, &location, &binary_name)?;
        run_command(&installed)
    }

    pub(super) struct Registration;

    fn read_entry(key: &RegKey) -> Result<Option<WindowsRunEntry>, StartupError> {
        match key.get_raw_value(PRODUCT_NAME) {
            Ok(value) if value.vtype == REG_SZ => {
                let entry = OsString::from_reg_value(&value)
                    .ok()
                    .filter(|command| command.to_reg_value().bytes == value.bytes)
                    .map_or(WindowsRunEntry::Other, WindowsRunEntry::Command);
                Ok(Some(entry))
            }
            Ok(_) => Ok(Some(WindowsRunEntry::Other)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(StartupError::OperationFailed),
        }
    }

    impl StartupRegistration for Registration {
        fn read(&self) -> Result<Option<WindowsRunEntry>, StartupError> {
            match RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN_KEY, KEY_QUERY_VALUE)
            {
                Ok(key) => read_entry(&key),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(_) => Err(StartupError::OperationFailed),
            }
        }

        fn write(&self, command: &OsStr) -> Result<(), StartupError> {
            let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
                .create_subkey_with_flags(RUN_KEY, KEY_QUERY_VALUE | KEY_SET_VALUE)
                .map_err(|_| StartupError::OperationFailed)?;
            if !is_owned(read_entry(&key)?, command)? {
                key.set_value(PRODUCT_NAME, &command.to_owned())
                    .map_err(|_| StartupError::OperationFailed)?;
            }
            Ok(())
        }

        fn delete(&self, command: &OsStr) -> Result<(), StartupError> {
            let key = match RegKey::predef(HKEY_CURRENT_USER)
                .open_subkey_with_flags(RUN_KEY, KEY_QUERY_VALUE | KEY_SET_VALUE)
            {
                Ok(key) => key,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(_) => return Err(StartupError::OperationFailed),
            };
            if is_owned(read_entry(&key)?, command)? {
                match key.delete_value(PRODUCT_NAME) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(_) => return Err(StartupError::OperationFailed),
                }
            }
            Ok(())
        }
    }
}

#[tauri::command]
#[specta::specta]
pub(crate) fn get_startup_state() -> Result<StartupState, StartupError> {
    #[cfg(windows)]
    {
        policy::read_state(
            windows::expected_command().as_deref(),
            &windows::Registration,
        )
    }
    #[cfg(not(windows))]
    {
        Ok(StartupState::unavailable())
    }
}

#[tauri::command]
#[specta::specta]
pub(crate) fn set_startup_enabled(enabled: bool) -> Result<StartupState, StartupError> {
    #[cfg(windows)]
    {
        policy::set_registration(
            windows::expected_command().as_deref(),
            &windows::Registration,
            enabled,
        )
    }
    #[cfg(not(windows))]
    {
        let _ = enabled;
        Err(StartupError::Unavailable)
    }
}
