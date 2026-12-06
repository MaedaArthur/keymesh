//! keymesh: menu bar app. Wires capture → variation → sound → engine and
//! keeps the tray menu in sync with the config.

// No console window on Windows. Logs then go nowhere: env_logger ignores
// write errors and std treats the missing stderr as a sink.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod packs;

use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use keymesh_capture::{Capture, CaptureError, Source};
use keymesh_engine::{Engine, Status};
use keymesh_sound::{SampleBank, SamplePack, SoundSource};
use keymesh_variation::{KeyEvent, Variation, VariationConfig};
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, RunEvent, Wry};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};

use crate::config::Config;

const TRAY: &str = "keymesh";
const VOLUMES: [u32; 4] = [25, 50, 75, 100];
/// Above this the delay is felt as lag: typically wireless headphones.
const HIGH_LATENCY_MS: u128 = 60;

/// What the capture thread touches on every key.
struct Core {
    variation: Variation,
    pack: SamplePack,
    enabled: bool,
    clicks: Option<Clicks>,
    clicks_enabled: bool,
}

/// Mouse and trackpad clicks: their own packs and variation, played by the
/// same engine from one merged bank.
struct Clicks {
    variation: Variation,
    mouse: SamplePack,
    trackpad: SamplePack,
    /// Where each pack's samples start in the engine's bank.
    mouse_offset: u16,
    trackpad_offset: u16,
}

impl Core {
    /// The keys' samples, then the clicks', as one bank for the engine.
    fn bank(&mut self) -> Arc<SampleBank> {
        let keys = self.pack.bank();
        let Some(clicks) = self.clicks.as_mut() else { return keys };
        let (mouse, trackpad) = (clicks.mouse.bank(), clicks.trackpad.bank());
        let (merged, offsets) = SampleBank::merged(&[&keys, &mouse, &trackpad]);
        (clicks.mouse_offset, clicks.trackpad_offset) = (offsets[1], offsets[2]);
        Arc::new(merged)
    }
}

/// Clicks follow the typing model, except that a fast second click (a
/// double-click) plays whole, as a real one does.
fn click_variation(keys: &VariationConfig) -> VariationConfig {
    VariationConfig { repeat_below_ms: 0.0, ..keys.clone() }
}

fn load_clicks(config: &Config, seed: u64) -> (Option<Clicks>, Option<String>) {
    let load = |id: &str| packs::load(id, config.tone.clone(), seed).map_err(|e| format!("click pack `{id}` failed ({e})"));
    match (load(&config.pointer.mouse), load(&config.pointer.trackpad)) {
        (Ok(mouse), Ok(trackpad)) => {
            let variation = Variation::new(click_variation(&config.variation), seed ^ 0xc11c);
            (Some(Clicks { variation, mouse, trackpad, mouse_offset: 0, trackpad_offset: 0 }), None)
        }
        (Err(e), _) | (_, Err(e)) => (None, Some(e)),
    }
}

struct AppState {
    core: Arc<Mutex<Core>>,
    engine: Arc<Engine>,
    config: Mutex<Config>,
    /// Pack actually loaded (differs from `config.pack` after a fallback).
    pack_name: Mutex<String>,
    config_warnings: Mutex<Vec<String>>,
    pack_warning: Mutex<Option<String>>,
    listening: AtomicBool,
    capture: Mutex<Option<Capture>>,
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let (config, config_warnings) = config::load(&config::path());
    for w in &config_warnings {
        log::warn!("{w}");
    }
    let seed: u64 = rand::random();
    let (pack, pack_warning) = packs::load_or_default(&config.pack, config.tone.clone(), seed);
    if let Some(w) = &pack_warning {
        log::warn!("{w}");
    }
    let pack_name = if pack_warning.is_some() { packs::DEFAULT.to_string() } else { config.pack.clone() };

    let (clicks, clicks_warning) = load_clicks(&config, seed);
    if let Some(w) = &clicks_warning {
        log::warn!("{w}");
    }
    let mut core = Core {
        variation: Variation::new(config.variation.clone(), seed),
        pack,
        enabled: config.enabled,
        clicks,
        clicks_enabled: config.pointer.enabled,
    };
    let engine = Arc::new(Engine::start(core.bank(), config.volume));
    let state = AppState {
        core: Arc::new(Mutex::new(core)),
        engine,
        config: Mutex::new(config),
        pack_name: Mutex::new(pack_name),
        config_warnings: Mutex::new(config_warnings),
        pack_warning: Mutex::new(pack_warning.or(clicks_warning)),
        listening: AtomicBool::new(false),
        capture: Mutex::new(None),
    };

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, None))
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            app.manage(state);
            apply_login_item(app.handle());

            let menu = build_menu(app.handle())?;
            TrayIconBuilder::with_id(TRAY)
                .icon_templated(Image::from_bytes(include_bytes!("../icons/tray.png"))?)
                .tooltip("keymesh")
                .menu(&menu)
                .show_menu_on_left_click(true)
                .on_menu_event(on_menu)
                .build(app)?;

            start_capture(app.handle().clone());
            watch_output(app.handle().clone());
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to start keymesh");

    app.run(|_, event| {
        // No windows: only "Quit" (which passes an exit code) ends the app.
        if let RunEvent::ExitRequested { api, code: None, .. } = event {
            api.prevent_exit();
        }
    });
}

fn start_capture(app: AppHandle) {
    if try_capture(&app) {
        return;
    }
    keymesh_capture::request_permission();
    thread::spawn(move || {
        while !try_capture(&app) {
            thread::sleep(Duration::from_secs(2));
        }
        refresh_menu(&app);
    });
}

fn try_capture(app: &AppHandle) -> bool {
    let state = app.state::<AppState>();
    let core = state.core.clone();
    let engine = state.engine.clone();
    let result = keymesh_capture::start(move |source, event| {
        let Ok(mut core) = core.lock() else { return };
        if !core.enabled {
            return;
        }
        let key = match event {
            KeyEvent::Pressed { key, .. } | KeyEvent::Released { key, .. } => key,
        };
        if source == Source::Keyboard {
            if let Some(stroke) = core.variation.on_event(event) {
                log::debug!("{:?} {:?} {:.3} {:.4}", stroke.kind, key.class, stroke.intensity, stroke.pitch);
                let spec = core.pack.voice(key, &stroke);
                engine.play(spec);
            }
            return;
        }
        if !core.clicks_enabled {
            return;
        }
        let Some(clicks) = core.clicks.as_mut() else { return };
        if let Some(stroke) = clicks.variation.on_event(event) {
            let (pack, offset) = match source {
                Source::Trackpad => (&mut clicks.trackpad, clicks.trackpad_offset),
                _ => (&mut clicks.mouse, clicks.mouse_offset),
            };
            let mut spec = pack.voice(key, &stroke);
            spec.sample = spec.sample.shifted(offset);
            engine.play(spec);
        }
    });
    match result {
        Ok(capture) => {
            log::info!("listening to the keyboard");
            *state.capture.lock().unwrap() = Some(capture);
            state.listening.store(true, Ordering::Relaxed);
            true
        }
        Err(CaptureError::PermissionDenied) => {
            log::debug!("waiting for keyboard monitoring permission");
            false
        }
        Err(e) => {
            log::warn!("capture: {e}");
            false
        }
    }
}

/// The audio stream comes up asynchronously and the output can change
/// (headphones plugged in): keep the menu's output line current.
fn watch_output(app: AppHandle) {
    thread::spawn(move || {
        let mut shown = None;
        let mut tick = 0u32;
        loop {
            thread::sleep(Duration::from_secs(2));
            tick = tick.wrapping_add(1);
            let engine = app.state::<AppState>().engine.clone();
            // Every ~10 s of typing: how steady key-to-sound was inside keymesh.
            if tick.is_multiple_of(5)
                && let Some(t) = engine.take_timing()
            {
                let ms = |d: Duration| d.as_secs_f64() * 1000.0;
                log::info!(
                    "timing: {} strokes, key to sound {:.2}–{:.2} ms (unscheduled it would be {:.2}–{:.2}), {} late",
                    t.strokes,
                    ms(t.min),
                    ms(t.max),
                    ms(t.unscheduled_min),
                    ms(t.unscheduled_max),
                    t.late
                );
            }
            let now = output_state(&engine).map(|(device, ms)| (device, ms / 5));
            if now != shown {
                if let Some((device, ms)) = output_state(&engine) {
                    log::info!("output: {device}, {ms} ms delay");
                }
                shown = now;
                refresh_menu(&app);
            }
        }
    });
}

/// The output device and its delay in ms, once the stream is up.
fn output_state(engine: &Engine) -> Option<(String, u128)> {
    let Status::Running { device, .. } = engine.status() else { return None };
    Some((device, engine.output_latency()?.as_millis()))
}

fn build_menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let state = app.state::<AppState>();
    let config = state.config.lock().unwrap().clone();
    let pack_name = state.pack_name.lock().unwrap().clone();

    let mut notices: Vec<MenuItem<Wry>> = Vec::new();
    if let Some((device, ms)) = output_state(&state.engine) {
        notices.push(disabled(app, &format!("Output: {device} · {ms} ms delay"))?);
        if ms > HIGH_LATENCY_MS {
            notices.push(disabled(app, "⚠️ Wireless-headphone delay: speakers or a cable are instant")?);
        }
    }
    if !state.listening.load(Ordering::Relaxed) {
        let label = if cfg!(target_os = "linux") { "⚠️ Keyboard access: join the input group…" } else { "⚠️ Allow keyboard access…" };
        notices.push(MenuItem::with_id(app, "permission", label, true, None::<&str>)?);
    }
    if let Status::Failed(e) = state.engine.status() {
        notices.push(disabled(app, &format!("⚠️ No audio output: {e}"))?);
    }
    if let Some(w) = state.pack_warning.lock().unwrap().as_ref() {
        notices.push(disabled(app, &format!("⚠️ {w}"))?);
    }
    for w in state.config_warnings.lock().unwrap().iter() {
        notices.push(disabled(app, &format!("⚠️ {w}"))?);
    }

    let sep = || PredefinedMenuItem::separator(app);
    let sound = CheckMenuItem::with_id(app, "toggle", "Sound on", true, config.enabled, None::<&str>)?;
    // Clicks: on/off, then a sound for the mouse and one for the trackpad.
    let click_packs = packs::pointer_catalog();
    let mut click_items = vec![CheckMenuItem::with_id(app, "clicks", "On", true, config.pointer.enabled, None::<&str>)?.kind()];
    for (slot, label, current) in [("mouse", "Mouse", &config.pointer.mouse), ("trackpad", "Trackpad", &config.pointer.trackpad)] {
        click_items.push(PredefinedMenuItem::separator(app)?.kind());
        click_items.push(disabled(app, label)?.kind());
        for p in &click_packs {
            let item = CheckMenuItem::with_id(app, format!("{slot}:{}", p.id), &p.name, true, p.id == *current, None::<&str>)?;
            click_items.push(item.kind());
        }
    }
    let clicks = Submenu::with_items(app, "Click sounds", true, &click_items.iter().map(|k| k as &dyn IsMenuItem<Wry>).collect::<Vec<_>>())?;
    let current_volume = (config.volume * 100.0).round() as u32;
    let volume_items = VOLUMES
        .iter()
        .map(|v| CheckMenuItem::with_id(app, format!("vol:{v}"), format!("{v}%"), true, *v == current_volume, None::<&str>))
        .collect::<tauri::Result<Vec<_>>>()?;
    let check = |p: &packs::PackInfo| {
        CheckMenuItem::with_id(app, format!("pack:{}", p.id), &p.name, true, p.id == pack_name, None::<&str>)
    };
    // One submenu per kind of sound; the one holding the current switch
    // carries a dot so it's easy to find again.
    let categories = packs::catalog()
        .iter()
        .map(|c| {
            let mut items = vec![disabled(app, &c.about)?.kind()];
            for p in &c.packs {
                items.push(check(p)?.kind());
            }
            let current = c.packs.iter().any(|p| p.id == pack_name);
            let label = if current { format!("{} •", c.name) } else { c.name.clone() };
            Submenu::with_items(app, label, true, &items.iter().map(|k| k as &dyn IsMenuItem<Wry>).collect::<Vec<_>>())
        })
        .collect::<tauri::Result<Vec<_>>>()?;
    let volume = Submenu::with_items(app, "Volume", true, &refs(&volume_items))?;
    let switch = Submenu::with_items(app, "Switch", true, &refs(&categories))?;

    let title = disabled(app, "keymesh")?;
    let login = CheckMenuItem::with_id(app, "login", "Start at login", true, config.start_at_login, None::<&str>)?;
    let open = MenuItem::with_id(app, "open-config", "Open config file", true, None::<&str>)?;
    let reload = MenuItem::with_id(app, "reload", "Reload config", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit keymesh", true, None::<&str>)?;

    let (s1, s2, s3) = (sep()?, sep()?, sep()?);
    let mut items: Vec<&dyn IsMenuItem<Wry>> = vec![&title];
    items.extend(notices.iter().map(|n| n as &dyn IsMenuItem<Wry>));
    items.extend([&s1 as &dyn IsMenuItem<Wry>, &sound, &clicks, &volume, &switch, &s2, &login, &open, &reload, &s3, &quit]);
    Menu::with_items(app, &items)
}

fn disabled(app: &AppHandle, text: &str) -> tauri::Result<MenuItem<Wry>> {
    let text: String = if text.chars().count() > 80 { text.chars().take(79).chain(['…']).collect() } else { text.into() };
    MenuItem::new(app, text, false, None::<&str>)
}

fn refs<T: IsMenuItem<Wry>>(items: &[T]) -> Vec<&dyn IsMenuItem<Wry>> {
    items.iter().map(|i| i as &dyn IsMenuItem<Wry>).collect()
}

fn refresh_menu(app: &AppHandle) {
    match build_menu(app) {
        Ok(menu) => {
            if let Some(tray) = app.tray_by_id(TRAY) {
                let _ = tray.set_menu(Some(menu));
            }
        }
        Err(e) => log::warn!("menu: {e}"),
    }
}

fn on_menu(app: &AppHandle, event: MenuEvent) {
    let state = app.state::<AppState>();
    let id = event.id().as_ref();
    match id {
        "toggle" => {
            let enabled = {
                let mut config = state.config.lock().unwrap();
                config.enabled = !config.enabled;
                config.enabled
            };
            state.core.lock().unwrap().enabled = enabled;
            persist(&state);
        }
        "clicks" => {
            let enabled = {
                let mut config = state.config.lock().unwrap();
                config.pointer.enabled = !config.pointer.enabled;
                config.pointer.enabled
            };
            state.core.lock().unwrap().clicks_enabled = enabled;
            persist(&state);
        }
        _ if id.starts_with("mouse:") || id.starts_with("trackpad:") => {
            let (slot, pack) = id.split_once(':').unwrap_or_default();
            {
                let mut config = state.config.lock().unwrap();
                if slot == "mouse" {
                    config.pointer.mouse = pack.into();
                } else {
                    config.pointer.trackpad = pack.into();
                }
            }
            switch_clicks(&state);
            persist(&state);
        }
        "login" => {
            // The config follows the OS: if that fails, the item stays as it was.
            let on = !state.config.lock().unwrap().start_at_login;
            match sync_login_item(app, on) {
                Ok(()) => {
                    state.config.lock().unwrap().start_at_login = on;
                    persist(&state);
                }
                Err(e) => log::warn!("start at login: {e}"),
            }
        }
        "open-config" => {
            open(&config::path().to_string_lossy(), true);
        }
        "reload" => {
            reload(&state);
            apply_login_item(app);
        }
        "permission" => {
            keymesh_capture::request_permission();
            if let Some(url) = keymesh_capture::permission_settings_url() {
                open(url, false);
            } else {
                log::warn!("{}", keymesh_capture::permission_help());
                open(LINUX_SETUP, false);
            }
        }
        "quit" => app.exit(0),
        _ => {
            if let Some(v) = id.strip_prefix("vol:").and_then(|v| v.parse::<f32>().ok()) {
                state.config.lock().unwrap().volume = v / 100.0;
                state.engine.set_volume(v / 100.0);
                persist(&state);
            } else if let Some(name) = id.strip_prefix("pack:") {
                state.config.lock().unwrap().pack = name.to_string();
                switch_pack(&state, name);
                persist(&state);
            }
        }
    }
    refresh_menu(app);
}

/// How to set keymesh up on Linux (the input group), for the menu's notice.
const LINUX_SETUP: &str = "https://github.com/MaedaArthur/keymesh#linux";

/// Opens a file or URL with the desktop's default app; `text` asks for a
/// text editor (macOS's, or Notepad on Windows, where .toml has no app).
fn open(target: &str, text: bool) {
    let mut command = match (cfg!(target_os = "macos"), cfg!(target_os = "windows")) {
        (true, _) => Command::new("open"),
        (_, true) if text => Command::new("notepad"),
        (_, true) => {
            let mut c = Command::new("cmd");
            c.args(["/C", "start", ""]);
            c
        }
        _ => Command::new("xdg-open"),
    };
    if text && cfg!(target_os = "macos") {
        command.arg("-t");
    }
    if let Err(e) = command.arg(target).spawn() {
        log::warn!("opening {target}: {e}");
    }
}

fn switch_pack(state: &AppState, name: &str) {
    let tone = state.config.lock().unwrap().tone.clone();
    let (pack, warning) = packs::load_or_default(name, tone, rand::random());
    if let Some(w) = &warning {
        log::warn!("{w}");
    }
    *state.pack_name.lock().unwrap() = if warning.is_some() { packs::DEFAULT.into() } else { name.into() };
    *state.pack_warning.lock().unwrap() = warning;
    let mut core = state.core.lock().unwrap();
    core.pack = pack;
    state.engine.set_bank(core.bank());
}

/// Reloads the click packs from the config and hands the engine the new bank.
fn switch_clicks(state: &AppState) {
    let config = state.config.lock().unwrap().clone();
    let (clicks, warning) = load_clicks(&config, rand::random());
    if let Some(w) = &warning {
        log::warn!("{w}");
    }
    let mut core = state.core.lock().unwrap();
    core.clicks = clicks;
    state.engine.set_bank(core.bank());
    drop(core);
    *state.pack_warning.lock().unwrap() = warning;
}

fn reload(state: &AppState) {
    let (config, warnings) = config::load(&config::path());
    for w in &warnings {
        log::warn!("{w}");
    }
    let pack_changed = config.pack != *state.pack_name.lock().unwrap();
    let (clicks, clicks_warning) = load_clicks(&config, rand::random());
    if let Some(w) = &clicks_warning {
        log::warn!("{w}");
    }
    {
        let mut core = state.core.lock().unwrap();
        core.enabled = config.enabled;
        core.variation.set_config(config.variation.clone());
        core.pack.set_tone(config.tone.clone());
        core.clicks = clicks;
        core.clicks_enabled = config.pointer.enabled;
        let bank = core.bank();
        state.engine.set_bank(bank);
    }
    *state.pack_warning.lock().unwrap() = clicks_warning;
    state.engine.set_volume(config.volume);
    *state.config_warnings.lock().unwrap() = warnings;
    *state.config.lock().unwrap() = config.clone();
    if pack_changed {
        switch_pack(state, &config.pack);
    }
    log::info!("config reloaded");
}

/// Makes the OS match `start_at_login` (at launch and after a reload): the
/// installer may have written the line before keymesh ever ran.
fn apply_login_item(app: &AppHandle) {
    let on = app.state::<AppState>().config.lock().unwrap().start_at_login;
    if let Err(e) = sync_login_item(app, on) {
        log::warn!("start at login: {e}");
    }
}

/// Adds or removes keymesh's login item: a LaunchAgent plist on macOS, an
/// XDG autostart entry on Linux, a `Run` registry value on Windows. Outside
/// macOS an existing entry is rewritten too, so it follows an AppImage or
/// .exe that was moved; on macOS a Login Item the user already approved is
/// left alone.
fn sync_login_item(app: &AppHandle, on: bool) -> Result<(), String> {
    let autostart = app.autolaunch();
    let enabled = autostart.is_enabled().map_err(|e| e.to_string())?;
    if on && (!enabled || !cfg!(target_os = "macos")) {
        autostart.enable().map_err(|e| e.to_string())?;
    } else if !on && enabled {
        autostart.disable().map_err(|e| e.to_string())?;
    }
    if on != enabled {
        log::info!("start at login: {}", if on { "on" } else { "off" });
    }
    Ok(())
}

/// Writes menu changes back to the file — unless it has problems, so we never
/// overwrite a hand-edited file the user still has to fix.
fn persist(state: &AppState) {
    if !state.config_warnings.lock().unwrap().is_empty() {
        log::info!("config.toml has problems; not saving menu changes to it");
        return;
    }
    let config = state.config.lock().unwrap().clone();
    if let Err(e) = config::save(&config::path(), &config) {
        log::warn!("saving config: {e}");
    }
}
