//! What Ruck keeps between runs: workspaces, settings, plugin data and a copy of each workspace.
//!
//! A thread writes the files, each one to a temporary file that then takes the real one's place.
//! Only the owner can read them, because they hold tokens and messages.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::JoinHandle;

use ruck_slack::Id;
use ruck_slack::client::Session;
use ruck_slack::privacy::{Level, Privacy};
use ruck_slack::proof;
use ruck_slack::store::Snapshot;
use rune::{Tx, Waker, WindowPlacement};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::looks::LOOKS;
use crate::own_theme;
use crate::theme::{self, Chrome, Look, Mode};
use crate::trail::Trail;

/// Where a message's menu offers to open it, or [`OpenIn::Off`] to keep that line away.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenIn {
    #[default]
    Off,
    Slack,
    Taut,
    Slick,
}

/// The app's own settings. Change them in `State::prefs`; `State::poll` saves them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Show a desktop notification for direct messages and mentions.
    pub notifications: bool,
    pub sidebar_hidden: bool,
    /// Zero where the user did not choose one: the sidebar then follows the window.
    pub sidebar_width: f32,
    /// The width of the lists on the tabs beside Home, which hold more.
    /// The list of direct messages. 0 until the user drags its edge.
    pub list_width: f32,
    /// The width of the side pane, or none for one that follows the window.
    pub pane_width: Option<f32>,
    /// The width of the split card, or none for one that follows the window.
    pub split_width: Option<f32>,
    /// How much of the Activity page the conversation beside the list takes, from 0 to 1.
    pub beside_list: f32,
    pub mode: Mode,
    /// The name of one of `looks::LOOKS`, or an own theme as Slack saves it.
    pub sidebar_theme: String,
    /// The name of a font in the preferences. Empty for Lato.
    pub font: String,
    pub spellcheck: bool,
    /// The dictionaries for it. Without any, those of the system's languages.
    pub languages: Vec<String>,
    /// What the user added to the dictionary.
    pub words: Vec<String>,
    /// The size of everything, as one of `simple::ZOOMS`.
    pub zoom: i8,
    /// Slack's simplified layout.
    pub simple: bool,
    /// In that layout, the actions of a message show under the pointer, not behind a button.
    pub simple_hover: bool,
    /// IDs of the sidebar sections that are closed.
    pub collapsed: BTreeSet<String>,
    /// What the user searched for, newest first.
    pub searches: Vec<String>,
    /// The shortcuts of apps that the user ran, newest first.
    pub shortcuts: Vec<String>,
    /// The devices for huddles, or none for those that the system uses.
    pub microphone: Option<String>,
    pub camera: Option<String>,
    pub speaker: Option<String>,
    /// The sound of the microphone stays as loud, or as noisy, as it is.
    pub keeps_gain: bool,
    pub keeps_noise: bool,
    /// What shows behind the user in their video: nothing, or a key of `huddle::scenery`.
    pub scenery: String,
    /// The user's own picture for that.
    pub scenery_file: Option<PathBuf>,
    /// The windows beside the main one, which open again.
    pub windows: Vec<crate::windows::Saved>,
    /// Ruck goes on behind its icon in the notification area when the main window closes.
    pub stays: bool,
    /// Restart for a downloaded update after a quiet spell.
    pub restart_when_idle: bool,
    /// Where a message's menu opens it, or nowhere.
    pub open_in: OpenIn,
    pub seen_welcome: bool,
    /// What opened Slack's links before Ruck did, as the system wrote it.
    pub links_before: Option<String>,
    /// Where files from Slack go, if the user chose a folder.
    pub download_folder: Option<PathBuf>,
    /// Ruck asks for the place of each file.
    pub download_asks: bool,
    /// How long focus mode lasts, and 0 for no end.
    pub focus_minutes: i64,
    /// The user closed the introduction to work with other companies.
    pub external_seen: bool,
    pub downloads: Vec<crate::downloads::Item>,
    /// The same while Ruck has the links only for a sign-in in the browser.
    pub links_borrowed: Option<String>,
    /// What a version of Ruck from before `privacy` may send. Such a version can come back when
    /// an update fails, so this is on only where the user allows all that it sends.
    shares_log: bool,
    /// None until the user changes it.
    privacy: Option<Privacy>,
    /// The plugin settings of Taut came over, or there were none to wait for.
    pub older_taken: bool,
    /// The time of the newest change that the user saw in What's new.
    pub news_seen: i64,
    /// The secret of this device for bug reports, from `trace::key`. Empty until the first one.
    pub report_key: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            notifications: true,
            sidebar_hidden: false,
            sidebar_width: 0.0,
            list_width: 0.0,
            pane_width: None,
            split_width: None,
            beside_list: 0.5,
            mode: Mode::default(),
            sidebar_theme: String::new(),
            font: String::new(),
            spellcheck: true,
            languages: Vec::new(),
            words: Vec::new(),
            zoom: 0,
            simple: false,
            simple_hover: false,
            collapsed: BTreeSet::new(),
            searches: Vec::new(),
            shortcuts: Vec::new(),
            microphone: None,
            camera: None,
            speaker: None,
            keeps_gain: false,
            keeps_noise: false,
            scenery: String::new(),
            scenery_file: None,
            windows: Vec::new(),
            stays: true,
            restart_when_idle: true,
            open_in: OpenIn::Off,
            seen_welcome: false,
            links_before: None,
            download_folder: None,
            download_asks: false,
            focus_minutes: 0,
            external_seen: false,
            downloads: Vec::new(),
            links_borrowed: None,
            shares_log: true,
            privacy: None,
            older_taken: false,
            news_seen: 0,
            report_key: String::new(),
        }
    }
}

/// Where a window is on the screen.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    position: (i32, i32),
    content: (i32, i32),
    size: (u32, u32),
    scale: f64,
    maximized: bool,
    full_screen: bool,
    restore: Option<((i32, i32), (u32, u32))>,
}

impl Frame {
    /// Moves a new window to where it was. Rune asks for the place, but a window manager of X11
    /// does not take that as the user's wish and chooses its own.
    pub fn put_back(self, now: &WindowPlacement, tx: &mut Tx) {
        let free = |maximized: bool, full_screen: bool| !maximized && !full_screen;
        let moved = free(self.maximized, self.full_screen)
            && free(now.maximized, now.full_screen)
            && self.content != now.content_position;
        if cfg!(target_os = "linux") && moved {
            let ((x, y), (w, h)) = (self.content, self.size);
            let points = |pixels: f64| (pixels / now.scale) as f32;
            let [x, y] = [x, y].map(|it| points(f64::from(it)));
            let [w, h] = [w, h].map(|it| points(f64::from(it)));
            tx.instant();
            tx.set_window_frame([x, y, w, h]);
        }
    }
}

impl From<WindowPlacement> for Frame {
    fn from(at: WindowPlacement) -> Self {
        Self {
            position: at.position,
            content: at.content_position,
            size: at.content_size,
            scale: at.scale,
            maximized: at.maximized,
            full_screen: at.full_screen,
            restore: at.restore,
        }
    }
}

impl From<Frame> for WindowPlacement {
    fn from(at: Frame) -> Self {
        Self {
            position: at.position,
            content_position: at.content,
            content_size: at.size,
            scale: at.scale,
            maximized: at.maximized,
            minimized: false,
            full_screen: at.full_screen,
            restore: at.restore,
            display: None,
            work_area: None,
        }
    }
}

impl Prefs {
    /// What Ruck may note about itself, and where that may go.
    pub fn privacy(&self) -> Privacy {
        let older = match self.shares_log {
            true => Level::Basic,
            // Bug reports had the log all the same.
            false => Level::Reports,
        };
        self.privacy.clone().unwrap_or_else(|| Privacy::of(older))
    }

    pub fn set_privacy(&mut self, privacy: Privacy) {
        self.shares_log = privacy.covers_older();
        self.privacy = Some(privacy);
    }

    /// The colours of the rail and the sidebar.
    pub fn chrome(&self) -> Chrome {
        if theme::is_focus() {
            return crate::looks::FOCUS;
        }
        let light = theme::is_page_light();
        if self.sidebar_theme.starts_with('{') {
            let own = own_theme::cached(&self.sidebar_theme, |own, _| own[usize::from(light)]);
            if let Some(own) = own {
                return own;
            }
        }
        let picked = |look: &&Look| look.name == self.sidebar_theme;
        let look = LOOKS.iter().find(picked).unwrap_or(&LOOKS[0]);
        if light { look.light } else { look.dark }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub app: Prefs,
    pub plugins: ruck_plugins::Settings,
}

/// A workspace the user signed in to.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    /// The workspace's ID. A second account in it has the user's ID behind that.
    pub id: Id,
    pub name: String,
    pub icon: Option<String>,
    pub session: Session,
    #[serde(default)]
    pub user: Option<Id>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspaces {
    /// The one to open at the next start.
    pub active: Option<Id>,
    pub list: Vec<Workspace>,
}

impl Workspaces {
    pub fn get(&self, id: &str) -> Option<&Workspace> {
        self.list.iter().find(|workspace| *workspace.id == *id)
    }

    /// Ruck's ID for this user in this workspace.
    pub fn id_for(&self, team: &Id, user: &str) -> Id {
        let of_user = |known: Option<&str>| {
            let same = |it: &&Workspace| *team_of(&it.id) == **team && it.user.as_deref() == known;
            self.list.iter().find(same).map(|it| it.id.clone())
        };
        // Older versions of Ruck did not save the user.
        let known = of_user(Some(user)).or_else(|| of_user(None));
        known.unwrap_or_else(|| match self.get(team) {
            Some(_) => Id::from(format!("{team}-{user}")),
            None => team.clone(),
        })
    }

    /// The one that opens at the start.
    pub fn first(&self) -> Option<&Id> {
        let any = || self.list.first().map(|workspace| &workspace.id);
        self.active.as_ref().or_else(any)
    }

    /// Adds a workspace, or replaces the one with the same ID in its place.
    pub fn put(&mut self, workspace: Workspace) {
        let known = self.list.iter_mut().find(|known| known.id == workspace.id);
        let Some(known) = known else {
            return self.list.push(workspace);
        };
        let before = std::mem::replace(known, workspace);
        self.drop_key(before.session);
    }

    pub fn remove(&mut self, id: &Id) {
        let at = self.list.iter().position(|workspace| workspace.id == *id);
        if let Some(at) = at {
            let gone = self.list.remove(at);
            self.drop_key(gone.session);
        }
    }

    /// Deletes the key of a session from the key store of the system, if no workspace needs it.
    fn drop_key(&self, session: Session) {
        if let Some(key) = session.key {
            let used = |workspace: &Workspace| workspace.session.key.as_ref() == Some(&key);
            if !self.list.iter().any(used) {
                proof::forget(key);
            }
        }
    }
}

/// The workspace of an account.
pub fn team_of(account: &str) -> &str {
    account.split('-').next().unwrap_or_default()
}

/// A workspace as the user left it.
#[derive(Serialize, Deserialize)]
pub struct Saved {
    pub open: Option<Id>,
    pub recent: Vec<Id>,
    /// The way back, which can lead to other workspaces.
    #[serde(default)]
    pub trail: Trail,
    pub store: Snapshot,
}

impl Saved {
    /// Reads a copy of another build. A damaged one only makes this start slower.
    fn rescue(bytes: &[u8]) -> Option<Self> {
        let mut value: Value = serde_json::from_slice(bytes).ok()?;
        Some(Self {
            open: serde_json::from_value(value["open"].take()).unwrap_or_default(),
            recent: serde_json::from_value(value["recent"].take()).unwrap_or_default(),
            trail: serde_json::from_value(value["trail"].take()).unwrap_or_default(),
            store: Snapshot::rescue(value["store"].take()),
        })
    }
}

/// Where the files are. Without a folder, nothing is read or written.
#[derive(Default)]
pub struct Files {
    folder: Option<PathBuf>,
    writer: Option<Writer>,
}

const SETTINGS: &str = "settings.json";
const WORKSPACES: &str = "workspaces.json";
const WINDOW: &str = "window.json";
const STORAGE: &str = "plugin-data.json";

impl Files {
    pub fn new(folder: Option<PathBuf>) -> Self {
        let Some(folder) = folder else {
            return Self::default();
        };
        if let Err(error) = private_folder(&folder) {
            eprintln!("ruck: cannot use {}: {error}", folder.display());
            return Self::default();
        }
        Self {
            writer: Writer::start().ok(),
            folder: Some(folder),
        }
    }

    pub fn settings(&self) -> Settings {
        self.read(SETTINGS)
    }

    pub fn save_settings(&self, settings: Settings) {
        self.write(SETTINGS, settings);
    }

    /// Keeps where the main window is. It has a file of its own, because it changes often.
    pub fn save_frame(&self, frame: Frame) {
        self.write(WINDOW, frame);
    }

    pub fn workspaces(&self) -> Workspaces {
        self.read(WORKSPACES)
    }

    pub fn save_workspaces(&self, workspaces: Workspaces) {
        self.write(WORKSPACES, workspaces);
    }

    pub fn storage(&self) -> Map<String, Value> {
        self.read(STORAGE)
    }

    pub fn save_storage(&self, data: Map<String, Value>) {
        self.write(STORAGE, data);
    }

    /// Reads a workspace's copy on another thread and wakes the app when it is there.
    pub fn load_copy(&self, workspace: &Id, waker: Option<Waker>) -> Option<mpsc::Receiver<Saved>> {
        let path = self.folder.as_ref()?.join(copy_name(workspace));
        read_copy(move || Some(path), waker)
    }

    pub fn save_copy(&self, account: &Id, copy: impl FnOnce() -> Saved) {
        if self.writer.is_some() {
            self.write(&copy_name(account), copy());
        }
    }

    pub fn forget_copy(&self, workspace: &Id) {
        if let (Some(folder), Some(writer)) = (&self.folder, &self.writer) {
            writer.send(folder.join(copy_name(workspace)), None);
        }
    }

    /// Waits until everything is on the disk. Only for the end of the app.
    pub fn finish(&mut self) {
        self.writer = None;
    }

    fn read<T: DeserializeOwned + Default>(&self, name: &str) -> T {
        let Some(path) = self.folder.as_ref().map(|folder| folder.join(name)) else {
            return T::default();
        };
        let Ok(bytes) = fs::read(&path) else {
            return T::default();
        };
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            // Keeps the user's file, because the next save writes over it.
            eprintln!("ruck: {} is damaged: {error}", path.display());
            fs::rename(&path, path.with_extension("json.broken")).ok();
            T::default()
        })
    }

    fn write(&self, name: &str, value: impl Serialize + Send + 'static) {
        if let (Some(folder), Some(writer)) = (&self.folder, &self.writer) {
            let encode = move || serde_json::to_vec(&value).unwrap_or_default();
            writer.send(folder.join(name), Some(Box::new(encode)));
        }
    }
}

/// Where the main window was.
pub fn frame(folder: &Path) -> Option<Frame> {
    serde_json::from_slice(&fs::read(folder.join(WINDOW)).ok()?).ok()
}

/// Reads the copy of the workspace that opens at the start, while the window is made.
pub fn first_copy(folder: PathBuf) -> Option<mpsc::Receiver<Saved>> {
    let path = move || {
        let bytes = fs::read(folder.join(WORKSPACES)).ok()?;
        let workspaces: Workspaces = serde_json::from_slice(&bytes).ok()?;
        Some(folder.join(copy_name(workspaces.first()?)))
    };
    read_copy(path, None)
}

fn read_copy(
    path: impl FnOnce() -> Option<PathBuf> + Send + 'static,
    waker: Option<Waker>,
) -> Option<mpsc::Receiver<Saved>> {
    let (send, receive) = mpsc::channel();
    let read = move || {
        let bytes = fs::read(path()?).ok()?;
        let saved = serde_json::from_slice(&bytes).ok();
        let sent = send.send(saved.or_else(|| Saved::rescue(&bytes))?);
        if let (Ok(()), Some(waker)) = (sent, waker) {
            waker();
        }
        Some(())
    };
    let thread = std::thread::Builder::new().name("ruck-copy".into());
    thread.spawn(read).ok()?;
    Some(receive)
}

fn copy_name(workspace: &Id) -> String {
    let safe: String = workspace
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    format!("workspace-{safe}.json")
}

type Encode = Box<dyn FnOnce() -> Vec<u8> + Send>;

/// The thread that writes. `None` as content deletes the file.
struct Writer {
    jobs: Option<mpsc::Sender<(PathBuf, Option<Encode>)>>,
    thread: Option<JoinHandle<()>>,
}

impl Writer {
    fn start() -> io::Result<Self> {
        let (jobs, queue) = mpsc::channel::<(PathBuf, Option<Encode>)>();
        let thread = std::thread::Builder::new()
            .name("ruck-files".into())
            .spawn(move || {
                while let Ok(first) = queue.recv() {
                    // Only the newest content of a file matters.
                    let waiting: BTreeMap<_, _> =
                        std::iter::once(first).chain(queue.try_iter()).collect();
                    for (path, encode) in waiting {
                        let result = match encode {
                            Some(encode) => replace(&path, &encode()),
                            None => fs::remove_file(&path),
                        };
                        if let Err(error) = result
                            && error.kind() != io::ErrorKind::NotFound
                        {
                            eprintln!("ruck: cannot save {}: {error}", path.display());
                        }
                    }
                }
            })?;
        Ok(Self {
            jobs: Some(jobs),
            thread: Some(thread),
        })
    }

    fn send(&self, path: PathBuf, encode: Option<Encode>) {
        if let Some(jobs) = &self.jobs {
            // The thread ends only when `jobs` is dropped.
            jobs.send((path, encode)).ok();
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.jobs = None;
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
    }
}

/// Writes a file that only its owner can read, all at once or not at all.
fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temporary = path.with_extension("tmp");
    // A file from an earlier crash may have other permissions.
    fs::remove_file(&temporary).ok();
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)
}

fn private_folder(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// Ruck's folder in the place where this system keeps settings.
pub fn default_folder() -> Option<PathBuf> {
    let from = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    if cfg!(target_os = "windows") {
        from("APPDATA").map(|path| path.join("Taut"))
    } else if cfg!(target_os = "macos") {
        from("HOME").map(|home| home.join("Library/Application Support/Taut"))
    } else {
        from("XDG_CONFIG_HOME")
            .or_else(|| from("HOME").map(|home| home.join(".config")))
            .map(|path| path.join("taut"))
    }
}

/// The folder of the user's own plugins. Creates it, so that Ruck can watch it.
pub fn plugin_folder(folder: &Path) -> Option<PathBuf> {
    let plugins = folder.join("plugins");
    private_folder(&plugins).ok()?;
    Some(plugins)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("ruck-{name}-{}", std::process::id()));
        fs::remove_dir_all(&path).ok();
        path
    }

    #[test]
    fn files_come_back_and_are_private() {
        let path = folder("files");
        let workspace = Workspace {
            id: "T1".into(),
            session: Session {
                token: "xoxc-1".into(),
                ..Session::default()
            },
            ..Workspace::default()
        };
        let mut files = Files::new(Some(path.clone()));
        for name in ["old", "new"] {
            let mut workspaces = Workspaces::default();
            workspaces.put(Workspace {
                name: name.into(),
                ..workspace.clone()
            });
            files.save_workspaces(workspaces);
        }
        files.finish();
        let read = Files::new(Some(path.clone())).workspaces();
        assert_eq!(read.list.len(), 1);
        assert_eq!(read.list[0].name, "new");
        assert_eq!(read.list[0].session.token, "xoxc-1");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&path.join(WORKSPACES)), 0o600);
            assert_eq!(mode(&path), 0o700);
        }
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn who_sent_no_log_before_still_sends_none() {
        let read = |file: &str| serde_json::from_str::<Prefs>(file).unwrap().privacy();
        assert_eq!(read(r#"{"shares_log":true}"#), Privacy::of(Level::Basic));
        assert_eq!(read(r#"{"shares_log":false}"#), Privacy::of(Level::Reports));

        // An older version takes over with the same file.
        for (level, sends) in [
            (Level::Nothing, false),
            (Level::Reports, false),
            (Level::Basic, true),
            (Level::Everything, true),
        ] {
            let mut prefs = Prefs::default();
            prefs.set_privacy(Privacy::of(level));
            let file = serde_json::to_value(&prefs).unwrap();
            assert_eq!(file["shares_log"], sends, "{level:?}");
            let again: Prefs = serde_json::from_value(file).unwrap();
            assert_eq!(again.privacy().level, level);
        }
    }

    #[test]
    fn a_damaged_file_is_kept_aside() {
        let path = folder("damaged");
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join(SETTINGS), "{\"app\": oops").unwrap();
        assert_eq!(
            Files::new(Some(path.clone())).settings(),
            Settings::default()
        );
        assert!(path.join("settings.json.broken").exists());
        fs::remove_dir_all(path).unwrap();
    }
}
