mod api;
mod backend;
mod client;
mod pet;
mod store;
mod ui;
mod web;

use anyhow::{Context, Result, bail};
use client::BackendClient;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use pet::{Action, Pet, Progression};
use std::{
    ffi::OsString,
    io::IsTerminal,
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const DEFAULT_BIND: &str = "127.0.0.1:3000";
const DEFAULT_URL: &str = "http://127.0.0.1:3000";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PetAnim {
    Feed,
    Play,
    Clean,
    Sleep,
    Wake,
    Medicine,
    Pet,
}

pub struct App {
    pet: Option<Pet>,
    progression: Option<Progression>,
    name: String,
    naming: bool,
    selected: usize,
    message: String,
    events: Vec<String>,
    frame: u64,
    server_offset: i64,
    active_anim: Option<PetAnim>,
    anim_ticks: u8,
}

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Help,
    Server { path: PathBuf, bind: SocketAddr },
    Health { url: String },
    Status { url: String },
    Tui { url: String },
}

enum WorkerRequest {
    Refresh { generation: u64 },
    Hatch { generation: u64, name: String },
    Care { generation: u64, action: Action },
    Stop,
}

enum WorkerResponse {
    Refresh {
        generation: u64,
        result: Result<api::Snapshot>,
    },
    Mutation {
        generation: u64,
        result: Result<api::Snapshot>,
    },
    Care {
        generation: u64,
        action: Action,
        result: Result<api::Snapshot>,
    },
}

#[derive(Debug, PartialEq, Eq)]
enum KeyAction {
    None,
    Quit,
    Hatch(String),
    Care(Action),
    Pet,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn default_path_from(xdg_data_home: Option<OsString>, home: Option<OsString>) -> PathBuf {
    if let Some(path) = xdg_data_home.filter(|p| !p.is_empty()) {
        PathBuf::from(path).join("tama-buddy/pet.sqlite3")
    } else if let Some(home) = home.filter(|p| !p.is_empty()) {
        PathBuf::from(home).join(".local/share/tama-buddy/pet.sqlite3")
    } else {
        PathBuf::from("tama-buddy.sqlite3")
    }
}

fn default_path() -> PathBuf {
    default_path_from(std::env::var_os("XDG_DATA_HOME"), std::env::var_os("HOME"))
}

fn parse_args<I, S>(args: I, default_save: PathBuf) -> Result<Command>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut path = default_save;
    let mut status = false;
    let mut health = false;
    let mut server = false;
    let mut tui = false;
    let mut url = DEFAULT_URL.to_owned();
    let mut bind: SocketAddr = DEFAULT_BIND.parse()?;
    let mut custom_db = false;
    let mut custom_url = false;
    let mut custom_bind = false;
    let mut args = args.into_iter().map(Into::into);

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--db" => {
                let raw = args.next().context("--db requires a path")?;
                if raw.is_empty() {
                    bail!("--db requires a non-empty path");
                }
                path = PathBuf::from(raw);
                custom_db = true;
            }
            "--status" => status = true,
            "--health" => health = true,
            "--server" => server = true,
            "--tui" => tui = true,
            "--url" => {
                url = args.next().context("--url requires a URL")?;
                custom_url = true;
            }
            "--bind" => {
                bind = args
                    .next()
                    .context("--bind requires an IP:PORT")?
                    .parse()
                    .context("Invalid bind address; use IP:PORT")?;
                custom_bind = true;
            }
            "--help" | "-h" => return Ok(Command::Help),
            _ => bail!("Unknown argument: {arg}. Use --help for usage."),
        }
    }

    let modes = [server, tui, status, health]
        .into_iter()
        .filter(|&m| m)
        .count();
    if modes > 1 {
        bail!("Choose only one mode: --server, --tui, --status, or --health.");
    }
    if server {
        if custom_url {
            bail!("--server cannot be combined with --url");
        }
        return Ok(Command::Server { path, bind });
    }
    if custom_db || custom_bind {
        bail!("--db and --bind are backend options. Use --server, or --url to connect a client.");
    }
    if health {
        Ok(Command::Health { url })
    } else if status {
        Ok(Command::Status { url })
    } else {
        Ok(Command::Tui { url })
    }
}

fn print_help(default_save: &std::path::Path) {
    println!(
        "Tama Buddy — a little friend in your terminal

Start backend: tama-buddy --server [--db PATH] [--bind IP:PORT]
Open web UI:   http://127.0.0.1:3000 in your browser
Open TUI:      tama-buddy --tui [--url http://127.0.0.1:3000]
Check status:  tama-buddy --status [--url http://127.0.0.1:3000]
Health check:  tama-buddy --health [--url http://127.0.0.1:3000]

With no mode flag, the TUI opens by default.
The backend owns SQLite and advances the simulation while the TUI is closed.
Default bind: 127.0.0.1:3000 (use --bind 0.0.0.0:3000 to share on your LAN)
Default save: {}

Controls: F feed · P play · C clean · S sleep/wake · M medicine · E pet
          ←/→ or H/L select · Enter act · R new egg (after death)
          Q / Esc / Ctrl+C quit",
        default_save.display()
    );
}

fn spawn_worker(
    client: BackendClient,
) -> Result<(mpsc::Sender<WorkerRequest>, mpsc::Receiver<WorkerResponse>)> {
    let (req_tx, req_rx) = mpsc::channel::<WorkerRequest>();
    let (res_tx, res_rx) = mpsc::channel::<WorkerResponse>();
    thread::Builder::new()
        .name("tama-http".into())
        .spawn(move || {
            while let Ok(request) = req_rx.recv() {
                let response = match request {
                    WorkerRequest::Refresh { generation } => WorkerResponse::Refresh {
                        generation,
                        result: client.refresh(),
                    },
                    WorkerRequest::Hatch { generation, name } => WorkerResponse::Mutation {
                        generation,
                        result: client.hatch(name),
                    },
                    WorkerRequest::Care { generation, action } => WorkerResponse::Care {
                        generation,
                        action,
                        result: client.care(action),
                    },
                    WorkerRequest::Stop => break,
                };
                if res_tx.send(response).is_err() {
                    break;
                }
            }
        })
        .context("Could not start HTTP client thread")?;
    Ok((req_tx, res_rx))
}

#[cfg(unix)]
fn spawn_termination_watcher() -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    let _ = thread::Builder::new()
        .name("tama-signals".into())
        .spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .build()
            else {
                return;
            };
            runtime.block_on(async move {
                use tokio::signal::unix::{SignalKind, signal};
                let mut sigterm = signal(SignalKind::terminate()).ok();
                let mut sighup = signal(SignalKind::hangup()).ok();
                let term_fut = async {
                    if let Some(s) = sigterm.as_mut() {
                        s.recv().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                };
                let hup_fut = async {
                    if let Some(s) = sighup.as_mut() {
                        s.recv().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                };
                tokio::select! {
                    _ = term_fut => {},
                    _ = hup_fut => {},
                }
                flag.store(true, Ordering::Relaxed);
            });
        });
    stop
}

#[cfg(not(unix))]
fn spawn_termination_watcher() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

fn plain_key(modifiers: KeyModifiers) -> bool {
    !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
}

fn handle_key(app: &mut App, key: KeyEvent, too_small: bool) -> KeyAction {
    if key.kind != KeyEventKind::Press {
        return KeyAction::None;
    }
    let is_ctrl_c = matches!(key.code, KeyCode::Char(c) if c.eq_ignore_ascii_case(&'c'))
        && key.modifiers.contains(KeyModifiers::CONTROL);
    if is_ctrl_c {
        return KeyAction::Quit;
    }
    if key.code == KeyCode::Esc {
        if !too_small && app.naming && app.pet.is_some() {
            app.naming = false;
            app.name.clear();
            return KeyAction::None;
        }
        return KeyAction::Quit;
    }
    if !app.naming
        && plain_key(key.modifiers)
        && matches!(key.code, KeyCode::Char(c) if c.eq_ignore_ascii_case(&'q'))
    {
        return KeyAction::Quit;
    }
    if too_small {
        return KeyAction::None;
    }

    if app.naming {
        if !plain_key(key.modifiers) {
            return KeyAction::None;
        }
        match key.code {
            KeyCode::Char(c) if !c.is_control() && app.name.chars().count() < 20 => {
                app.name.push(c);
            }
            KeyCode::Backspace => {
                app.name.pop();
            }
            KeyCode::Enter => {
                let name = app.name.trim();
                let name = if name.is_empty() { "Mochi" } else { name }.to_owned();
                return KeyAction::Hatch(name);
            }
            _ => {}
        }
        return KeyAction::None;
    }

    if !plain_key(key.modifiers) {
        return KeyAction::None;
    }
    match key.code {
        KeyCode::Left | KeyCode::BackTab => {
            app.selected = (app.selected + 4) % 5;
            KeyAction::None
        }
        KeyCode::Right | KeyCode::Tab => {
            app.selected = (app.selected + 1) % 5;
            KeyAction::None
        }
        KeyCode::Char(c) => match c.to_ascii_lowercase() {
            'h' => {
                app.selected = (app.selected + 4) % 5;
                KeyAction::None
            }
            'l' => {
                app.selected = (app.selected + 1) % 5;
                KeyAction::None
            }
            ' ' => KeyAction::Care(
                [
                    Action::Feed,
                    Action::Play,
                    Action::Clean,
                    Action::Sleep,
                    Action::Medicine,
                ][app.selected],
            ),
            'f' => KeyAction::Care(Action::Feed),
            'p' => KeyAction::Care(Action::Play),
            'c' => KeyAction::Care(Action::Clean),
            's' => KeyAction::Care(Action::Sleep),
            'm' => KeyAction::Care(Action::Medicine),
            'e' => KeyAction::Pet,
            'r' if app.pet.as_ref().is_some_and(|p| !p.alive()) => {
                app.naming = true;
                app.name.clear();
                KeyAction::None
            }
            _ => KeyAction::None,
        },
        KeyCode::Enter => KeyAction::Care(
            [
                Action::Feed,
                Action::Play,
                Action::Clean,
                Action::Sleep,
                Action::Medicine,
            ][app.selected],
        ),
        _ => KeyAction::None,
    }
}

fn main() -> Result<()> {
    let default_save = default_path();
    let command = parse_args(std::env::args().skip(1), default_save.clone())?;
    match command {
        Command::Help => {
            print_help(&default_save);
            Ok(())
        }
        Command::Server { path, bind } => backend::run(&path, bind),
        Command::Health { url } => {
            let client = BackendClient::new(&url)?;
            client.health()?;
            println!("ok");
            Ok(())
        }
        Command::Status { url } => {
            let client = BackendClient::new(&url)?;
            let snapshot = client.refresh()?;
            if let Some(p) = snapshot.pet {
                let stage = snapshot
                    .progression
                    .as_ref()
                    .map(|pr| pr.stage.as_str())
                    .unwrap_or_else(|| p.stage(snapshot.server_time));
                println!(
                    "{} · {} · {}\nFullness {} | Joy {} | Energy {} | Hygiene {} | Health {}",
                    p.name,
                    stage,
                    p.mood(),
                    p.fullness,
                    p.happiness,
                    p.energy,
                    p.hygiene,
                    p.health
                );
                println!(
                    "Bond level {} | Care points {}",
                    p.bond_level(),
                    p.care_points
                );
            } else {
                println!("No buddy yet. Run tama-buddy --tui to hatch your first egg.");
            }
            println!("Backend: {url}");
            Ok(())
        }
        Command::Tui { url } => {
            if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
                bail!("The TUI needs an interactive terminal. Use --status for text output.");
            }
            let client = BackendClient::new(&url)?;
            let snapshot = client.refresh()?;
            let server_offset = snapshot.server_time.saturating_sub(now());
            let pet = snapshot.pet;
            let message = snapshot.message.unwrap_or_else(|| {
                if pet.is_none() {
                    "Connected. Name your buddy and press Enter to hatch.".into()
                } else {
                    "Connected. Your little buddy missed you.".into()
                }
            });
            let mut app = App {
                naming: pet.is_none(),
                pet,
                progression: snapshot.progression,
                name: String::new(),
                selected: 0,
                message,
                events: snapshot.events,
                frame: 0,
                server_offset,
                active_anim: None,
                anim_ticks: 0,
            };
            let terminate = spawn_termination_watcher();
            let (req_tx, res_rx) = spawn_worker(client)?;
            let mut terminal = ratatui::init();
            let result = run(&mut terminal, &mut app, &req_tx, &res_rx, &terminate);
            let _ = req_tx.send(WorkerRequest::Stop);
            ratatui::restore();
            result.context("Tama Buddy stopped unexpectedly")?;
            println!("See you soon! Your buddy lives on in the backend.");
            Ok(())
        }
    }
}

fn run(
    terminal: &mut ratatui::DefaultTerminal,
    app: &mut App,
    req_tx: &mpsc::Sender<WorkerRequest>,
    res_rx: &mpsc::Receiver<WorkerResponse>,
    terminate: &AtomicBool,
) -> Result<()> {
    let mut last_poll = Instant::now();
    let mut last_frame = Instant::now();
    let mut disconnected = false;
    let mut poll_in_flight = false;
    let mut mutation_in_flight = false;
    let mut generation: u64 = 0;

    loop {
        if terminate.load(Ordering::Relaxed) {
            return Ok(());
        }

        while let Ok(response) = res_rx.try_recv() {
            match response {
                WorkerResponse::Refresh {
                    generation: req_gen,
                    result,
                } => {
                    poll_in_flight = false;
                    last_poll = Instant::now();
                    if req_gen != generation || mutation_in_flight {
                        continue;
                    }
                    match result {
                        Ok(snapshot) => {
                            if disconnected {
                                app.message = "Reconnected to your buddy.".into();
                            }
                            disconnected = false;
                            app.apply(snapshot);
                        }
                        Err(error) => {
                            disconnected = true;
                            app.message = format!("{error} Reconnecting…");
                        }
                    }
                }
                WorkerResponse::Mutation {
                    generation: req_gen,
                    result,
                } => {
                    if req_gen == generation {
                        mutation_in_flight = false;
                    }
                    last_poll = Instant::now();
                    match result {
                        Ok(snapshot) => {
                            disconnected = false;
                            app.apply(snapshot);
                        }
                        Err(error) => {
                            app.message = error.to_string();
                        }
                    }
                }
                WorkerResponse::Care {
                    generation: req_gen,
                    action,
                    result,
                } => {
                    if req_gen == generation {
                        mutation_in_flight = false;
                    }
                    last_poll = Instant::now();
                    match result {
                        Ok(snapshot) => {
                            disconnected = false;
                            let applied = snapshot.action_applied.unwrap_or(false);
                            let sleeping = snapshot.pet.as_ref().is_some_and(|p| p.sleeping);
                            app.apply(snapshot);
                            if applied && app.pet.as_ref().is_some_and(Pet::alive) {
                                app.active_anim = Some(match action {
                                    Action::Feed => PetAnim::Feed,
                                    Action::Play => PetAnim::Play,
                                    Action::Clean => PetAnim::Clean,
                                    Action::Sleep => {
                                        if sleeping {
                                            PetAnim::Sleep
                                        } else {
                                            PetAnim::Wake
                                        }
                                    }
                                    Action::Medicine => PetAnim::Medicine,
                                });
                                app.anim_ticks = 14;
                            }
                        }
                        Err(error) => {
                            app.message = error.to_string();
                        }
                    }
                }
            }
        }

        if !poll_in_flight && !mutation_in_flight && last_poll.elapsed() >= Duration::from_secs(1) {
            poll_in_flight = true;
            let _ = req_tx.send(WorkerRequest::Refresh { generation });
        }

        let display_time = app.server_now(now());
        let mut too_small = false;
        terminal.draw(|f| {
            let area = f.area();
            too_small = area.width < ui::MIN_WIDTH || area.height < ui::MIN_HEIGHT;
            ui::draw(f, app, display_time);
        })?;
        if last_frame.elapsed() >= Duration::from_millis(200) {
            app.frame = app.frame.wrapping_add(1);
            if app.anim_ticks > 0 {
                app.anim_ticks -= 1;
                if app.anim_ticks == 0 {
                    app.active_anim = None;
                }
            }
            last_frame = Instant::now();
        }

        if !event::poll(Duration::from_millis(100))? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        match handle_key(app, key, too_small) {
            KeyAction::None => {}
            KeyAction::Quit => return Ok(()),
            KeyAction::Pet => {
                if let Some(p) = &app.pet
                    && p.alive()
                {
                    if p.sleeping {
                        app.active_anim = Some(PetAnim::Sleep);
                        app.anim_ticks = 8;
                        app.message = format!("{} murmurs happily in their sleep… zzz", p.name);
                    } else {
                        app.active_anim = Some(PetAnim::Pet);
                        app.anim_ticks = 12;
                        app.message = format!("You gently pet {}. Purr~", p.name);
                    }
                }
            }
            KeyAction::Hatch(name) if !mutation_in_flight => {
                generation = generation.wrapping_add(1);
                mutation_in_flight = true;
                let _ = req_tx.send(WorkerRequest::Hatch { generation, name });
            }
            KeyAction::Care(action) if !mutation_in_flight => {
                generation = generation.wrapping_add(1);
                mutation_in_flight = true;
                let _ = req_tx.send(WorkerRequest::Care { generation, action });
            }
            _ => {}
        }
    }
}

impl App {
    fn server_now(&self, local_now: i64) -> i64 {
        local_now.saturating_add(self.server_offset)
    }

    fn apply(&mut self, snapshot: api::Snapshot) {
        self.server_offset = snapshot.server_time.saturating_sub(now());
        if snapshot.pet.is_none() {
            if !self.naming {
                self.naming = true;
                self.name.clear();
            }
            self.active_anim = None;
            self.anim_ticks = 0;
        } else if snapshot.pet.as_ref().is_some_and(Pet::alive) {
            self.naming = false;
        } else {
            self.active_anim = None;
            self.anim_ticks = 0;
        }
        self.pet = snapshot.pet;
        self.progression = snapshot.progression;
        if self.events != snapshot.events
            && let Some(event) = snapshot.events.first()
        {
            self.message = event.clone();
        }
        self.events = snapshot.events;
        if let Some(message) = snapshot.message {
            self.message = message;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app(pet: Option<Pet>, naming: bool) -> App {
        App {
            pet,
            progression: None,
            name: String::new(),
            naming,
            selected: 0,
            message: String::new(),
            events: vec![],
            frame: 0,
            server_offset: 0,
            active_anim: None,
            anim_ticks: 0,
        }
    }

    #[test]
    fn default_path_filters_empty_env_vars() {
        assert_eq!(
            default_path_from(
                Some(OsString::from("/data")),
                Some(OsString::from("/home/u"))
            ),
            PathBuf::from("/data/tama-buddy/pet.sqlite3")
        );
        assert_eq!(
            default_path_from(Some(OsString::new()), Some(OsString::from("/home/u"))),
            PathBuf::from("/home/u/.local/share/tama-buddy/pet.sqlite3")
        );
        assert_eq!(
            default_path_from(Some(OsString::new()), Some(OsString::new())),
            PathBuf::from("tama-buddy.sqlite3")
        );
        assert_eq!(
            default_path_from(None, None),
            PathBuf::from("tama-buddy.sqlite3")
        );
    }

    #[test]
    fn parse_args_defaults_and_validation() {
        let save = PathBuf::from("/tmp/save.sqlite3");

        assert_eq!(
            parse_args(Vec::<&str>::new(), save.clone()).unwrap(),
            Command::Tui {
                url: DEFAULT_URL.into()
            }
        );
        assert_eq!(
            parse_args(["--server"], save.clone()).unwrap(),
            Command::Server {
                path: save.clone(),
                bind: "127.0.0.1:3000".parse().unwrap(),
            }
        );
        assert_eq!(
            parse_args(["--health", "--url", "http://127.0.0.1:4000"], save.clone()).unwrap(),
            Command::Health {
                url: "http://127.0.0.1:4000".into(),
            }
        );
        assert_eq!(
            parse_args(["--status"], save.clone()).unwrap(),
            Command::Status {
                url: DEFAULT_URL.into(),
            }
        );
        assert_eq!(
            parse_args(["--db", "/custom.db", "--help"], save.clone()).unwrap(),
            Command::Help
        );

        assert!(parse_args(["--server", "--db", ""], save.clone()).is_err());
        assert!(parse_args(["--server", "--health"], save.clone()).is_err());
        assert!(parse_args(["--tui", "--health"], save.clone()).is_err());
        assert!(parse_args(["--status", "--health"], save.clone()).is_err());
        assert!(parse_args(["--health", "--db", "/x.db"], save.clone()).is_err());
        assert!(parse_args(["--tui", "--bind", "127.0.0.1:3000"], save.clone()).is_err());
        assert!(parse_args(["--server", "--url", "http://127.0.0.1:3000"], save).is_err());
    }

    #[test]
    fn app_apply_reenters_naming_when_pet_becomes_none() {
        let mut app = test_app(Some(Pet::new("Mochi".into(), 1000)), false);
        app.name = "Stale".into();
        app.apply(api::Snapshot {
            pet: None,
            progression: None,
            events: vec![],
            message: None,
            server_time: now() + 120,
            action_applied: None,
        });
        assert!(app.naming);
        assert!(app.pet.is_none());
        assert!(app.name.is_empty());
        assert!((app.server_offset - 120).abs() <= 2);

        // Subsequent pet: None polls while already naming must preserve typed input.
        app.name = "Nori".into();
        app.apply(api::Snapshot {
            pet: None,
            progression: None,
            events: vec![],
            message: None,
            server_time: now() + 121,
            action_applied: None,
        });
        assert!(app.naming);
        assert_eq!(app.name, "Nori");
    }

    #[test]
    fn key_handling_respects_case_modifiers_cancel_and_small_terminal() {
        let mut app = test_app(Some(Pet::new("Mochi".into(), 1000)), false);

        // Uppercase shortcuts work
        assert_eq!(
            handle_key(
                &mut app,
                KeyEvent::new(KeyCode::Char('F'), KeyModifiers::SHIFT),
                false
            ),
            KeyAction::Care(Action::Feed)
        );
        assert_eq!(
            handle_key(
                &mut app,
                KeyEvent::new(KeyCode::Char('Q'), KeyModifiers::SHIFT),
                false
            ),
            KeyAction::Quit
        );
        // E / Shift+E pets buddy, Ctrl+E does not
        assert_eq!(
            handle_key(
                &mut app,
                KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE),
                false
            ),
            KeyAction::Pet
        );
        assert_eq!(
            handle_key(
                &mut app,
                KeyEvent::new(KeyCode::Char('E'), KeyModifiers::SHIFT),
                false
            ),
            KeyAction::Pet
        );
        assert_eq!(
            handle_key(
                &mut app,
                KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL),
                false
            ),
            KeyAction::None
        );
        // Ctrl+F does NOT fire care
        assert_eq!(
            handle_key(
                &mut app,
                KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL),
                false
            ),
            KeyAction::None
        );
        // Ctrl+C (even uppercase) quits
        assert_eq!(
            handle_key(
                &mut app,
                KeyEvent::new(KeyCode::Char('C'), KeyModifiers::CONTROL),
                false
            ),
            KeyAction::Quit
        );
        // Small terminal ignores care keys but allows Esc/Ctrl+C/Q
        assert_eq!(
            handle_key(
                &mut app,
                KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
                true
            ),
            KeyAction::None
        );
        assert_eq!(
            handle_key(
                &mut app,
                KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
                true
            ),
            KeyAction::Quit
        );

        // Naming rejects Ctrl/Alt characters
        app.naming = true;
        assert_eq!(
            handle_key(
                &mut app,
                KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
                false
            ),
            KeyAction::None
        );
        assert!(app.name.is_empty());

        // Esc cancels replacing a dead pet instead of quitting
        app.pet.as_mut().unwrap().health = 0;
        assert_eq!(
            handle_key(
                &mut app,
                KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
                false
            ),
            KeyAction::None
        );
        assert!(!app.naming);
    }
}
