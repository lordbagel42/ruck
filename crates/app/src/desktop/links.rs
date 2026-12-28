//! Which program the system starts for `slack://` links. These wait for the system, so call them
//! away from the UI thread.

use rune::AppHandle;

use crate::state::State;

#[derive(Debug, PartialEq, Eq)]
pub enum Holder {
    Ruck,
    Nobody,
    /// Another program, by its name.
    Other(String),
}

#[cfg(target_os = "macos")]
pub use mac::{give_back, holder, take};
#[cfg(not(target_os = "macos"))]
pub use others::{give_back, holder, take};

#[cfg(not(target_os = "macos"))]
mod others {
    use std::path::Path;
    use std::sync::Arc;

    use super::*;
    use crate::desktop::{APP, SCHEME};

    /// Who has the links. Nothing where Ruck cannot take them.
    pub fn holder(app: &AppHandle<State>) -> Option<Holder> {
        keep_menu_entry();
        let status = wait(app.url_scheme_status(SCHEME)).ok()?;
        status.can_claim.then_some(match status.handler {
            None => Holder::Nobody,
            Some(handler) if handler.is_current_app => Holder::Ruck,
            Some(handler) => {
                Holder::Other(handler.name.unwrap_or_else(|| "another app".to_owned()))
            }
        })
    }

    /// Takes the links. Gives what [`give_back`] needs.
    pub fn take(app: &AppHandle<State>) -> Result<String, String> {
        keep_menu_entry();
        let before = wait(app.claim_url_scheme(SCHEME));
        before
            .map(|before| before.to_string())
            .map_err(|error| error.to_string())
    }

    /// Gives the links to the program that had them before, if Ruck still has them.
    pub fn give_back(app: &AppHandle<State>, before: Option<&str>) -> Result<(), String> {
        let before = before.and_then(|before| before.parse().ok());
        let done = wait(app.restore_url_scheme(SCHEME, before.as_ref()));
        done.map(|_| ()).map_err(|error| error.to_string())
    }

    /// Waits for an answer of the system, away from the UI thread.
    fn wait<T>(answer: impl Future<Output = T>) -> T {
        use std::task::{Context, Poll, Wake, Waker};
        struct Unpark(std::thread::Thread);
        impl Wake for Unpark {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }
        }
        let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
        let mut answer = std::pin::pin!(answer);
        loop {
            match answer.as_mut().poll(&mut Context::from_waker(&waker)) {
                Poll::Ready(out) => return out,
                Poll::Pending => std::thread::park(),
            }
        }
    }

    /// Copies the menu entry of the installed package for the user. The system finds a link's program
    /// through such an entry, and Rune would write one that hides Ruck from the menu. Also makes sure
    /// the entry passes the link as an argument: Rune reuses an entry without `%u` as it is, and
    /// then the system starts Ruck with no link.
    fn keep_menu_entry() {
        if !cfg!(target_os = "linux") {
            return;
        }
        let home = || Some(Path::new(&std::env::var_os("HOME")?).join(".local/share"));
        let own = std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from);
        let Some(own) = own.or_else(home) else { return };
        let file = format!("applications/{APP}.desktop");
        let shared = std::env::var("XDG_DATA_DIRS").unwrap_or_default();
        let shared = if shared.is_empty() {
            "/usr/local/share:/usr/share"
        } else {
            &shared
        };
        let mut found = shared
            .split(':')
            .map(|folder| Path::new(folder).join(&file));
        let own = own.join(&file);
        if let Some(found) = found.find(|path| path.exists())
            && let Some(folder) = own.parent()
            && !own.exists()
        {
            std::fs::create_dir_all(folder).ok();
            std::fs::copy(found, &own).ok();
        }
        let Ok(contents) = std::fs::read_to_string(&own) else {
            return;
        };
        if let Some(fixed) = with_url_argument(&contents) {
            std::fs::write(&own, fixed).ok();
        }
    }

    /// Adds `%u` to the menu entry's `Exec=` when it has no field code that passes a link.
    fn with_url_argument(contents: &str) -> Option<String> {
        let mut in_entry = false;
        let mut changed = false;
        let mut out = Vec::new();
        for line in contents.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                in_entry = trimmed == "[Desktop Entry]";
            } else if in_entry
                && !changed
                && let Some((key, value)) = trimmed.split_once('=')
                && key.trim() == "Exec"
                && !passes_url(value)
            {
                out.push(format!("{line} %u"));
                changed = true;
                continue;
            }
            out.push(line.to_owned());
        }
        if !changed {
            return None;
        }
        let mut result = out.join("\n");
        if contents.ends_with('\n') {
            result.push('\n');
        }
        Some(result)
    }

    /// Whether an `Exec=` value has a field code that passes the URL: `%u` or `%U`.
    fn passes_url(exec: &str) -> bool {
        let mut chars = exec.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                continue;
            }
            match chars.next() {
                Some('%') => {}
                Some('u' | 'U') => return true,
                _ => {}
            }
        }
        false
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn adds_url_argument_to_exec() {
            let entry = "[Desktop Entry]\nType=Application\nExec=\"/home/u/.local/bin/ruck\"\n";
            let fixed = with_url_argument(entry).unwrap();
            assert_eq!(
                fixed,
                "[Desktop Entry]\nType=Application\nExec=\"/home/u/.local/bin/ruck\" %u\n"
            );
        }

        #[test]
        fn keeps_url_argument_that_is_present() {
            for exec in ["Exec=ruck %u", "Exec=ruck --hidden %U"] {
                let entry = format!("[Desktop Entry]\n{exec}\n");
                assert_eq!(with_url_argument(&entry), None, "{exec}");
            }
        }

        #[test]
        fn escaped_percent_is_not_a_field_code() {
            let entry = "[Desktop Entry]\nExec=\"/home/%%u/ruck\"\n";
            let fixed = with_url_argument(entry).unwrap();
            assert_eq!(fixed, "[Desktop Entry]\nExec=\"/home/%%u/ruck\" %u\n");
        }

        #[test]
        fn leaves_action_entries_alone() {
            let entry =
                "[Desktop Entry]\nExec=ruck\n\n[Desktop Action new-window]\nExec=ruck --hidden\n";
            let fixed = with_url_argument(entry).unwrap();
            assert_eq!(
                fixed,
                "[Desktop Entry]\nExec=ruck %u\n\n[Desktop Action new-window]\nExec=ruck --hidden\n"
            );
        }
    }
}

/// macOS gives a scheme to the app that ran last, among those that name it. So Ruck.app does not
/// name it. `scripts/links.swift` is a little app that does. It is a part of Ruck.app where macOS
/// does not see an app, and gets on the computer only when the user gives the links to Ruck.
#[cfg(target_os = "macos")]
mod mac {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::*;
    use crate::persist;

    /// The app as Ruck brings it. A build without a package has none.
    fn brought() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let app = exe.parent()?.parent()?.join("Resources/links");
        app.exists().then_some(app)
    }

    /// The app where macOS finds it.
    fn placed() -> Option<PathBuf> {
        Some(persist::default_folder()?.join("Taut Links.app"))
    }

    fn run(app: &Path, words: &[&str]) -> Result<String, String> {
        let done = Command::new(app.join("Contents/MacOS/links"))
            .args(words)
            .output()
            .map_err(|error| error.to_string())?;
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
        if done.status.success() {
            Ok(text(&done.stdout))
        } else {
            Err(text(&done.stderr))
        }
    }

    pub fn holder(_: &AppHandle<State>) -> Option<Holder> {
        let found = run(&brought()?, &["status"]).ok()?;
        if found.is_empty() {
            return Some(Holder::Nobody);
        }
        let found = Path::new(&found);
        if Some(found) == placed().as_deref() {
            return Some(Holder::Ruck);
        }
        let name = found.file_stem()?.to_string_lossy();
        Some(Holder::Other(name.into_owned()))
    }

    pub fn take(_: &AppHandle<State>) -> Result<String, String> {
        let missing = || "This copy of Ruck is not complete".to_owned();
        let (from, to) = (
            brought().ok_or_else(missing)?,
            placed().ok_or_else(missing)?,
        );
        std::fs::remove_dir_all(&to).ok();
        // This keeps the signature, the links and the permissions of files.
        let copied = Command::new("/usr/bin/ditto").args([&from, &to]).status();
        if !copied.is_ok_and(|status| status.success()) {
            return Err("The helper app cannot be copied".to_owned());
        }
        run(&to, &["take"])
    }

    pub fn give_back(_: &AppHandle<State>, before: Option<&str>) -> Result<(), String> {
        let Some(app) = placed().filter(|app| app.exists()) else {
            return Ok(());
        };
        let done = run(&app, &["give", before.unwrap_or_default()]);
        // Without it, no link can come here any longer.
        std::fs::remove_dir_all(&app).ok();
        done.map(|_| ())
    }
}
