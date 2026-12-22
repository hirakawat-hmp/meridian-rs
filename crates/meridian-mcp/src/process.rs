//! Processes that outlive the MCP server.

use std::fs::File;
use std::process::{Command, Stdio};

use crate::error::Result;
use crate::store::Store;

/// Starts this program anew with `args`. `log`, in the home folder, takes what it prints.
pub fn spawn(store: &Store, args: &[&str], log: &str) -> Result<()> {
    let log = File::create(store.home.join(log))?;
    let command = || -> Result<Command> {
        let mut command = Command::new(std::env::current_exe()?);
        command.args(args).env("MERIDIAN_HOME", &store.home);
        command.stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log.try_clone()?);
        Ok(command)
    };
    #[cfg(unix)]
    let mut child = std::os::unix::process::CommandExt::process_group(&mut command()?, 0).spawn()?;
    #[cfg(windows)]
    let mut child = {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW and CREATE_NEW_PROCESS_GROUP
        const DETACHED: u32 = 0x0800_0000 | 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        // Claude stops a server along with its job. Some jobs do not let a process leave.
        command()?
            .creation_flags(DETACHED | CREATE_BREAKAWAY_FROM_JOB)
            .spawn()
            .or_else(|_| command().and_then(|mut c| Ok(c.creation_flags(DETACHED).spawn()?)))?
    };
    // Takes note of its end, so that it does not stay as a zombie.
    std::thread::spawn(move || child.wait());
    Ok(())
}
