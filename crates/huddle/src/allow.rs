//! Whether the system lets Ruck use the camera and the microphone. Only macOS asks the user.
//!
//! macOS keeps an answer together with the signature of the app that got it. For an app with another
//! signature it then says no and never asks. So the first time that macOS says no before Ruck has
//! seen an answer of the user, Ruck forgets the old answer, and macOS asks. An answer that the user
//! gave to this Ruck stays.

use std::{path::PathBuf, sync::OnceLock};

/// Where Ruck notes that the user has answered.
static FOLDER: OnceLock<PathBuf> = OnceLock::new();

/// Lets Ruck forget answers that the user gave to an older one, and keep in this folder that they
/// have given a new one. Without this no answer is forgotten.
pub fn renew_access(folder: PathBuf) {
    // The folder does not change while the app runs.
    let _ = FOLDER.set(folder);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Allowed,
    /// The system asks the user now.
    Asks,
    Forbidden,
}

#[cfg(not(target_os = "macos"))]
pub fn microphone() -> Access {
    Access::Allowed
}

#[cfg(target_os = "macos")]
pub use system::{Kind, ask, microphone};

#[cfg(target_os = "macos")]
mod system {
    use std::{
        fs,
        process::Command,
        sync::{
            atomic::{AtomicU8, Ordering},
            mpsc::channel,
        },
        thread::{sleep, spawn},
        time::Duration,
    };

    use rune_media_av::{
        camera::Camera,
        recorder::{MediaPermission, Recorder},
    };

    use super::{Access, FOLDER};
    use crate::steps::Steps;

    const APP: &str = "app.taut.native";

    #[derive(Clone, Copy, Debug)]
    pub enum Kind {
        Camera,
        Microphone,
    }

    impl Kind {
        fn state(self) -> MediaPermission {
            match self {
                Self::Camera => Camera::permission(),
                Self::Microphone => Recorder::permission(),
            }
        }

        /// The answer of the user. Without a question it comes at once.
        fn request(self) -> MediaPermission {
            let (tell, told) = channel();
            let done = move |answer| {
                let _ = tell.send(answer);
            };
            match self {
                Self::Camera => Camera::request_permission(done),
                Self::Microphone => Recorder::request_permission(done),
            }
            told.recv().unwrap_or(MediaPermission::Denied)
        }

        /// Makes macOS forget its answer, and tells what came of it.
        fn forget(self) -> String {
            let mut forget = Command::new("/usr/bin/tccutil");
            forget.arg("reset").arg(format!("{self:?}")).arg(APP);
            let told = match forget.output() {
                Ok(done) => format!(
                    "{}, {}{}",
                    done.status,
                    String::from_utf8_lossy(&done.stdout).trim(),
                    String::from_utf8_lossy(&done.stderr).trim()
                ),
                Err(error) => error.to_string(),
            };
            for _ in 0..20 {
                if self.state() != MediaPermission::Denied {
                    break;
                }
                sleep(Duration::from_millis(50));
            }
            told
        }
    }

    /// Asks the user if they have not answered yet, and waits for them. An error tells what macOS
    /// said.
    pub fn ask(kind: Kind) -> Result<(), String> {
        let first = kind.state();
        if first == MediaPermission::Granted {
            return Ok(());
        }
        let note = FOLDER
            .get()
            .map(|folder| folder.join(format!("asked-{kind:?}")));
        let is_old = first == MediaPermission::Denied && note.as_ref().is_some_and(|n| !n.exists());
        let forgot = if is_old {
            kind.forget()
        } else {
            "no".to_owned()
        };
        let before = kind.state();
        let answer = kind.request();
        if before == MediaPermission::Undetermined
            && let Some(note) = note
        {
            // Without the note, Ruck asks a user who said no once more.
            fs::write(note, "").ok();
        }
        let told = format!("{first:?}, reset: {forgot}, then {before:?}, answer: {answer:?}");
        let steps = Steps {
            attendee: String::new(),
            connection: 0,
        };
        steps.step(
            "permission",
            &[("kind", &format!("{kind:?}")), ("told", &told)],
        );
        match answer {
            MediaPermission::Granted => Ok(()),
            _ => Err(told),
        }
    }

    /// Whether Ruck can listen now. The first call without an answer makes macOS ask.
    pub fn microphone() -> Access {
        const NEW: u8 = 0;
        const ASKS: u8 = 1;
        const DONE: u8 = 2;
        static STAGE: AtomicU8 = AtomicU8::new(NEW);

        if Kind::Microphone.state() == MediaPermission::Granted {
            return Access::Allowed;
        }
        match STAGE.compare_exchange(NEW, ASKS, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                spawn(|| {
                    // The state tells it to the next call.
                    ask(Kind::Microphone).ok();
                    STAGE.store(DONE, Ordering::Release);
                });
                Access::Asks
            }
            Err(ASKS) => Access::Asks,
            Err(_) => Access::Forbidden,
        }
    }
}
