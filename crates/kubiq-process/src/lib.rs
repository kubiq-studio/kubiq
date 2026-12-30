//! How Kubiq starts a child process that has no screen.
//!
//! The application frees its own console at boot (`kubiq_app::detach_console`). Windows gives a new
//! console, with a window, to each console child of a process that has none. The window stays open
//! for as long as the child runs. So each child that talks over pipes or an exit code starts through
//! [`command`], or goes through [`no_window`] when something else made its [`Command`].
//!
//! Do not use this for a child that the user must see, or for a pane: a pane has a pseudo-terminal.

use std::ffi::OsStr;
use std::process::Command;

/// The Windows process creation flag for a console with no window.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A [`Command`] for `program` that opens no console window on Windows. The same as
/// [`Command::new`] on other systems.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    no_window(&mut command);
    command
}

/// Make `command` open no console window on Windows. It does nothing on other systems.
///
/// `creation_flags` replaces the flags that were set before. A caller that needs one more flag sets
/// all of them itself, with [`CREATE_NO_WINDOW`] (`kubiq_cells::process` does).
pub fn no_window(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

#[cfg(all(test, windows))]
mod tests {
    /// A console with no window answers a null window handle.
    #[test]
    fn a_child_has_no_console_window() {
        let script = "Add-Type -Name W -Namespace K -MemberDefinition \
            '[DllImport(\"kernel32.dll\")] public static extern System.IntPtr GetConsoleWindow();'; \
            [K.W]::GetConsoleWindow().ToInt64()";
        let out = super::command("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "0", "{out:?}");
    }
}
