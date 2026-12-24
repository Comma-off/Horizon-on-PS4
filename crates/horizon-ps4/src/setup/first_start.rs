//! What happens before the game opens its window: the saved sign-in is renewed or a new one made,
//! and missing game files are installed. It runs on the plain text screen, with the pad.

use super::{Step, fetch, msa};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// Cross.
    Confirm,
    /// Circle.
    Back,
    Up,
    Down,
}

/// The screen and the pad.
pub trait Ui {
    /// Shows a title and lines in place of what was there.
    fn page(&self, title: &str, lines: &[&str]);
    /// A button that went down since the last call.
    fn key(&self) -> Option<Key>;
    /// A line for the log. Never a code or a token.
    fn note(&self, line: &str);
}

/// How the player's files get installed: [`super::install`], or a stand-in in tests.
pub type Install<'a> =
    &'a (dyn Fn(&AtomicBool, &(dyn Fn(Step) + Sync)) -> Result<(), String> + Sync);

pub struct Setup<'a> {
    pub endpoints: msa::Endpoints,
    /// This build's Azure app; none in a build without sign-in.
    pub client_id: Option<&'a str>,
    /// Holds the account and the session file.
    pub base: &'a Path,
    pub prepared: &'a (dyn Fn() -> bool + Sync),
    pub install: Install<'a>,
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Start the game, signed in when there is a session file for `--session-file`.
    Play { session: Option<PathBuf> },
    Quit,
}

impl Setup<'_> {
    fn account_file(&self) -> PathBuf {
        self.base.join("account.json")
    }

    /// The saved account's player name.
    pub fn signed_in_as(&self) -> Option<String> {
        msa::Account::load(&self.account_file()).map(|account| account.name)
    }

    /// The home screen's Play: signed in when there is a saved account, else offline.
    pub fn play(&self, ui: &dyn Ui) -> Outcome {
        if (self.prepared)() && self.signed_in_as().is_none() {
            ui.page("Starting Horizon", &[]);
            return Outcome::Play { session: None };
        }
        self.run(ui)
    }

    pub fn sign_in_now(&self, ui: &dyn Ui) {
        if let Some(id) = self.client_id {
            // Gone back or failed, the player has seen so and stays signed out.
            let _ = self.account(ui, id);
        }
    }

    /// Asks first, then takes the sign-in off this console.
    pub fn sign_out(&self, ui: &dyn Ui) {
        ui.page(
            "Sign out?",
            &[
                "Your worlds and settings stay. You can sign in again at any time.",
                "",
                "Cross: sign out",
                "Circle: stay signed in",
            ],
        );
        if ask(ui) != Key::Confirm {
            return;
        }
        for file in [self.account_file(), self.base.join("session.json")] {
            match std::fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    ui.note(&format!("Setup: not signed out: {}: {e}", file.display()));
                    ui.page("Signing out didn't work", &[&e.to_string(), "", "Circle: back"]);
                    ask(ui);
                    return;
                }
                _ => {}
            }
        }
        ui.note("Setup: signed out");
    }

    pub fn run(&self, ui: &dyn Ui) -> Outcome {
        let account = match self.client_id {
            Some(id) => match self.account(ui, id) {
                Ok(account) => account,
                Err(quit) => return quit,
            },
            None => None,
        };
        if !(self.prepared)() {
            if account.is_none() {
                ui.note("Setup: no game files, and no sign-in to fetch them with");
                let text = if self.client_id.is_some() {
                    "Connect to the internet and sign in to download them."
                } else {
                    msa::NOT_CONFIGURED
                };
                ui.page("The game files are missing", &[text, "", "Circle: close Horizon"]);
                while ask(ui) != Key::Back {}
                return Outcome::Quit;
            }
            if !self.files(ui) {
                return Outcome::Quit;
            }
        }
        let session = account.and_then(|account| {
            let path = self.base.join("session.json");
            match account.write_session(&path) {
                Ok(()) => Some(path),
                Err(e) => {
                    ui.note(&format!("Setup: {e}"));
                    None
                }
            }
        });
        ui.page("Starting Horizon", &[]);
        Outcome::Play { session }
    }

    /// The signed-in player. None: they play offline, which needs the files to be here already.
    fn account(&self, ui: &dyn Ui, id: &str) -> Result<Option<msa::Account>, Outcome> {
        let path = self.account_file();
        if let Some(saved) = msa::Account::load(&path) {
            if !saved.needs_renewal() {
                return Ok(Some(saved));
            }
            ui.page("Signing in", &[&format!("Welcome back, {}.", saved.name)]);
            match saved.renewed(&self.endpoints, id) {
                Ok(account) => {
                    self.keep(ui, &account, &path);
                    return Ok(Some(account));
                }
                Err(e) => {
                    ui.note(&format!("Setup: the sign-in was not renewed: {e}"));
                    let again = e == msa::SIGN_IN_AGAIN || e == msa::DOES_NOT_OWN;
                    // No internet, say: the game still runs, without online play.
                    if !again && (self.prepared)() {
                        return Ok(None);
                    }
                }
            }
        }
        loop {
            match self.sign_in(ui, id) {
                Ok(account) => {
                    self.keep(ui, &account, &path);
                    return Ok(Some(account));
                }
                Err(None) if (self.prepared)() => return Ok(None),
                Err(None) => return Err(Outcome::Quit),
                Err(Some(e)) => {
                    ui.note(&format!("Setup: sign-in failed: {e}"));
                    ui.page(
                        "The sign-in didn't work",
                        &[&e, "", "Cross: try again", self.way_back()],
                    );
                    if ask(ui) == Key::Back {
                        return if (self.prepared)() { Ok(None) } else { Err(Outcome::Quit) };
                    }
                }
            }
        }
    }

    fn way_back(&self) -> &'static str {
        if (self.prepared)() { "Circle: stay signed out" } else { "Circle: close Horizon" }
    }

    fn keep(&self, ui: &dyn Ui, account: &msa::Account, path: &Path) {
        ui.note("Setup: signed in");
        // Unsaved, it only means signing in again the next time.
        if let Err(e) = account.save(path) {
            ui.note(&format!("Setup: {e}"));
        }
    }

    /// `Err(None)`: the player went back.
    fn sign_in(&self, ui: &dyn Ui, id: &str) -> Result<msa::Account, Option<String>> {
        ui.page("Sign in with Microsoft", &["Asking Microsoft for a code..."]);
        let code = msa::start(&self.endpoints, id).map_err(Some)?;
        let address = code.verification_uri.trim_start_matches("https://");
        ui.page(
            "Sign in with Microsoft",
            &[
                "1. On your phone or PC, open this page:",
                &format!("      {address}"),
                "",
                "2. Type this code:",
                &format!("      {}", code.user_code),
                "",
                "3. Sign in with the account that owns Minecraft: Java Edition.",
                "   If the page stays blank, try another browser or your phone.",
                "",
                "This screen goes on by itself.",
                "",
                self.way_back(),
            ],
        );
        let (result, cancelled) =
            in_background(ui, &|cancel| msa::wait(&self.endpoints, id, &code, cancel), &|| {});
        result.map_err(|e| (!cancelled).then_some(e))
    }

    /// Whether the files are there in the end.
    fn files(&self, ui: &dyn Ui) -> bool {
        loop {
            ui.note("Setup: getting the game files");
            let step = Mutex::new(None::<Step>);
            let shown = Mutex::new(String::new());
            let (result, cancelled) = in_background(
                ui,
                &|cancel| {
                    (self.install)(cancel, &|now| {
                        *step.lock().unwrap_or_else(|e| e.into_inner()) = Some(now);
                    })
                },
                &|| {
                    let now = step.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    let text = describe(now.as_ref());
                    // The last steps take no notice of Circle.
                    let stop = match now {
                        Some(Step::Assembling(_) | Step::Sounds(_) | Step::Packing) => "Almost done. Please wait.",
                        _ => "Circle: stop",
                    };
                    let mut shown = shown.lock().unwrap_or_else(|e| e.into_inner());
                    if *shown != text {
                        ui.page(
                            "Getting Minecraft from Mojang",
                            &[
                                &text,
                                "",
                                "This is only needed once. You can close Horizon during the",
                                "download: it goes on from there the next time.",
                                "",
                                stop,
                            ],
                        );
                        *shown = text;
                    }
                },
            );
            let Err(e) = result else {
                ui.note("Setup: the game files are ready");
                return true;
            };
            ui.note(&format!("Setup: no game files: {e}"));
            let title = if cancelled { "Stopped" } else { "The download didn't work" };
            let text = if cancelled { fetch::CANCELLED } else { &e };
            ui.page(title, &[text, "", "Cross: try again", "Circle: close Horizon"]);
            if ask(ui) == Key::Back {
                return false;
            }
        }
    }
}

fn describe(step: Option<&Step>) -> String {
    match step {
        None => "Asking Mojang what to download...".into(),
        Some(Step::Checking { done, total }) => {
            format!("Checking what is already here: {} of {} MB", done >> 20, total >> 20)
        }
        Some(Step::Downloading { done, total }) => {
            let percent = done * 100 / (*total).max(1);
            format!("Downloading: {percent}% ({} of {} MB)", done >> 20, total >> 20)
        }
        Some(Step::Assembling(done)) => {
            format!("Preparing the files: {:.0}%", done.clamp(0.0, 1.0) * 100.0)
        }
        Some(Step::Sounds(done)) => {
            format!("Adding the sounds: {:.0}%", done.clamp(0.0, 1.0) * 100.0)
        }
        Some(Step::Packing) => "Packing the files for quick loading...".into(),
    }
}

fn ask(ui: &dyn Ui) -> Key {
    loop {
        if let Some(key @ (Key::Confirm | Key::Back)) = ui.key() {
            return key;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Runs `work` while `show` keeps the screen up to date and Circle cancels. Also whether it was
/// cancelled.
pub(crate) fn in_background<T: Send>(
    ui: &dyn Ui,
    work: &(dyn Fn(&AtomicBool) -> Result<T, String> + Sync),
    show: &dyn Fn(),
) -> (Result<T, String>, bool) {
    let cancel = AtomicBool::new(false);
    let result = std::thread::scope(|scope| {
        let cancel = &cancel;
        let thread = std::thread::Builder::new()
            .name("first start".into())
            .stack_size(8 << 20)
            .spawn_scoped(scope, move || work(cancel))
            .map_err(|e| format!("Could not start a thread: {e}"))?;
        while !thread.is_finished() {
            if ui.key() == Some(Key::Back) {
                cancel.store(true, Relaxed);
            }
            show();
            std::thread::sleep(Duration::from_millis(50));
        }
        thread.join().unwrap_or_else(|_| Err("It stopped because of a fault.".into()))
    });
    (result, cancel.load(Relaxed))
}

#[cfg(test)]
mod tests {
    use super::super::mock::{Server, folder};
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    /// Answers each `(page title, key)` once that page is up.
    struct Player {
        script: RefCell<VecDeque<(&'static str, Key)>>,
        pages: RefCell<Vec<String>>,
        log: RefCell<String>,
    }

    impl Player {
        fn new(script: &[(&'static str, Key)]) -> Self {
            Self {
                script: RefCell::new(script.iter().copied().collect()),
                pages: RefCell::default(),
                log: RefCell::default(),
            }
        }
        fn saw(&self, text: &str) -> bool {
            self.pages.borrow().iter().any(|p| p.contains(text))
        }
    }

    impl Ui for Player {
        fn page(&self, title: &str, lines: &[&str]) {
            self.pages.borrow_mut().push(format!("{title}\n{}", lines.join("\n")));
        }
        fn key(&self) -> Option<Key> {
            let (title, key) = self.script.borrow().front().copied()?;
            let up = self.pages.borrow().last().is_some_and(|p| p.starts_with(title));
            up.then(|| {
                self.script.borrow_mut().pop_front();
                key
            })
        }
        fn note(&self, line: &str) {
            self.log.borrow_mut().push_str(line);
        }
    }

    fn run(
        server: &Server,
        dir: &Path,
        client_id: Option<&str>,
        player: &Player,
        install: Install<'_>,
    ) -> Outcome {
        let ready = dir.join("ready");
        Setup {
            endpoints: msa::tests::endpoints(server),
            client_id,
            base: dir,
            prepared: &|| ready.is_file(),
            install,
        }
        .run(player)
    }

    #[test]
    fn a_new_player_signs_in_then_downloads_and_the_next_start_asks_nothing() {
        let (server, dir) = (Server::new(), folder("first"));
        msa::tests::services(&server, msa::tests::OWNED);
        server.answer("/ms/token", 200, msa::tests::TOKENS);
        let ready = dir.join("ready");
        let tries = Mutex::new(0);
        let install: Install<'_> = &|_, step| {
            step(Step::Downloading { done: 50 << 20, total: 100 << 20 });
            std::thread::sleep(Duration::from_millis(200));
            let mut tries = tries.lock().unwrap();
            *tries += 1;
            if *tries == 1 {
                return Err("The connection dropped.".into());
            }
            std::fs::write(&ready, "").map_err(|e| e.to_string())
        };
        let player = Player::new(&[("The download didn't work", Key::Confirm)]);
        let outcome = run(&server, &dir, Some("app"), &player, install);
        let session = dir.join("session.json");
        assert_eq!(outcome, Outcome::Play { session: Some(session.clone()) });
        assert!(session.is_file());
        assert!(player.saw("ABCD") && player.saw("microsoft.com/link"));
        assert!(player.saw("50% (50 of 100 MB)"), "{:?}", player.pages);
        assert!(!player.log.borrow().contains("ABCD"), "the code stays out of the log");

        let player = Player::new(&[]);
        let outcome = run(&server, &dir, Some("app"), &player, &|_, _| panic!("installed twice"));
        assert_eq!(outcome, Outcome::Play { session: Some(session) });
        assert_eq!(server.requests("/ms/devicecode").len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn no_files_come_without_a_sign_in() {
        let (server, dir) = (Server::new(), folder("refused"));
        msa::tests::services(&server, r#"{"items":[]}"#);
        server.answer("/ms/token", 200, msa::tests::TOKENS);
        let install: Install<'_> = &|_, _| panic!("installed for nobody");
        let player = Player::new(&[("The sign-in didn't work", Key::Back)]);
        assert_eq!(run(&server, &dir, Some("app"), &player, install), Outcome::Quit);
        assert!(player.saw(msa::DOES_NOT_OWN));
        let player = Player::new(&[("The game files are missing", Key::Back)]);
        assert_eq!(run(&server, &dir, None, &player, install), Outcome::Quit);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn signing_out_asks_first_and_takes_every_token_off_the_console() {
        let (server, dir) = (Server::new(), folder("signout"));
        msa::tests::services(&server, msa::tests::OWNED);
        server.answer("/ms/token", 200, msa::tests::TOKENS);
        std::fs::write(dir.join("ready"), "").unwrap();
        run(&server, &dir, Some("app"), &Player::new(&[]), &|_, _| Ok(()));
        let ready = dir.join("ready");
        let setup = Setup {
            endpoints: msa::tests::endpoints(&server),
            client_id: Some("app"),
            base: &dir,
            prepared: &|| ready.is_file(),
            install: &|_, _| Ok(()),
        };
        setup.sign_out(&Player::new(&[("Sign out?", Key::Back)]));
        assert!(setup.signed_in_as().is_some());
        setup.sign_out(&Player::new(&[("Sign out?", Key::Down), ("Sign out?", Key::Confirm)]));
        assert!(!dir.join("account.json").exists() && !dir.join("session.json").exists());
        assert_eq!(setup.play(&Player::new(&[])), Outcome::Play { session: None });
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn going_back_plays_offline_once_the_files_are_there() {
        let (server, dir) = (Server::new(), folder("offline"));
        msa::tests::services(&server, msa::tests::OWNED);
        server.answer("/ms/token", 400, r#"{"error":"authorization_pending"}"#);
        std::fs::write(dir.join("ready"), "").unwrap();
        let player = Player::new(&[("Sign in with Microsoft", Key::Back)]);
        let outcome = run(&server, &dir, Some("app"), &player, &|_, _| Ok(()));
        assert_eq!(outcome, Outcome::Play { session: None });
        std::fs::remove_dir_all(dir).unwrap();
    }
}
