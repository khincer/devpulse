//! A process for the tests of `process_job`. A program with a console brings a `conhost.exe` into
//! its job, which would be counted with it, so this one has none.
#![windows_subsystem = "windows"]

use std::{env, error::Error, fs::File, process::Command, thread::sleep, time::Duration};

/// `stay` writes its file and keeps running, `parent` immediately starts a `stay` and waits for
/// it, and `mark` writes its file and ends.
fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let (Some(role), Some(file)) = (args.next(), args.next()) else {
        return Err("expected a role and a file".into());
    };
    if role == "parent" {
        let program = env::current_exe()?;
        Command::new(program).arg("stay").arg(file).status()?;
        return Ok(());
    }
    File::create(file)?;
    if role == "stay" {
        // Longer than any test, but not forever if one leaves it behind.
        sleep(Duration::from_secs(60));
    }
    Ok(())
}
