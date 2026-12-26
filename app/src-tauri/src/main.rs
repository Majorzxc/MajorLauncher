// В релизе не открываем консольное окно рядом с лаунчером.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Окно лаунчера. Здесь только мост между интерфейсом и ядром: команды
//! принимают запрос окна, вызывают ядро и возвращают результат. Решения
//! (что скачать, что запустить, какой цвет допустим) принимает ядро.

mod accounts;
mod ai;
mod analyzer;
mod builds;
mod catalog;
mod content;
mod export;
mod game_options;
mod importer;
mod mods;
mod optimize;
mod play;
mod selfupdate;
mod servers;
mod settings;
mod skins;
mod snapshots;
mod tasks;
mod updates;
mod upgrade;

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use majorlauncher_core::busy::{self, Hold};
use majorlauncher_core::{Config, ConfigStore, DataDir, DownloadOptions, Downloader};
use tauri::window::Color;
use tauri::{
    AppHandle, Manager, RunEvent, State, Theme, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};

/// Флаги WebView2: стандартные флаги Tauri плюс отключение GPU.
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --disable-gpu --disable-software-rasterizer";

/// Ошибки уходят в окно текстом: ядро уже пишет их понятным языком.
pub type CmdResult<T> = Result<T, String>;

pub struct AppState {
    pub config: Mutex<ConfigStore>,
    pub http: Downloader,
    pub play: Mutex<play::PlayState>,
    pub relocation: Mutex<Relocation>,
    pub tasks: Mutex<tasks::Tasks>,
    /// Диск с данными сменил букву при этом запуске — окно скажет об этом один раз.
    pub data_moved: Mutex<Option<(String, String)>>,
    /// Фоновые обновления модов и сборок из каталога.
    pub updates: Mutex<updates::Updates>,
    /// Новая версия самого лаунчера.
    pub launcher: Mutex<selfupdate::LauncherUpdate>,
    /// Папка журнала лаунчера («Собрать логи»).
    pub log_dir: PathBuf,
}

/// Перенос папки данных: пока он идёт, остальные команды её не трогают.
#[derive(Default)]
pub struct Relocation {
    pub active: bool,
    pub cancel: Arc<AtomicBool>,
    /// Старая папка после копирования на другой диск — её удаляет только игрок.
    pub old: Option<PathBuf>,
}

impl AppState {
    /// Папка данных или понятная ошибка, если её ещё не выбрали.
    pub fn data(&self) -> CmdResult<DataDir> {
        if self.relocating() {
            return Err("идёт перенос папки данных — подождите, пока он закончится".into());
        }
        let data = self
            .config
            .lock()
            .unwrap()
            .get()
            .data_dir
            .clone()
            .map(DataDir::new)
            .ok_or_else(|| "папка данных ещё не выбрана".to_string())?;
        // Диск отключён или сменил букву: не создавать на его месте новых
        // папок (на этой букве может оказаться другой диск).
        if !data.root().is_dir() {
            return Err(format!(
                "папка данных {} не найдена — диск отключён или сменил букву",
                data.root().display()
            ));
        }
        Ok(data)
    }
}

impl AppState {
    pub fn relocating(&self) -> bool {
        self.relocation.lock().unwrap().active
    }

    /// Занять сборку на время изменения: пока жив [`Hold`], её не запустить и
    /// ничего другого с ней не начать. Отказ — если она запущена (игра держит
    /// файлы и пишет миры) или с ней уже что-то делается. `what` — что
    /// делается: «обновляются моды»; `after` — что сделать после игры:
    /// «удалите её».
    pub fn hold(&self, data: &DataDir, id: &str, what: &str, after: &str) -> CmdResult<Hold> {
        // Под замком игры: запуск проверяет занятость тоже под ним, и
        // одновременно они не начнутся.
        let play = self.play.lock().unwrap();
        if play.status.phase != play::Phase::Idle && play.status.build.as_deref() == Some(id) {
            return Err(format!(
                "сборка запущена или готовится к запуску — {after} после игры"
            ));
        }
        busy::build(data, id, what).map_err(text)
    }

    /// То же для короткой правки: два быстрых нажатия подряд — не ошибка,
    /// второе немного подождёт первое.
    pub async fn hold_soon(
        &self,
        data: &DataDir,
        id: &str,
        what: &str,
        after: &str,
    ) -> CmdResult<Hold> {
        for _ in 0..30 {
            if busy::with_build(data, id).is_none() {
                break;
            }
            majorlauncher_core::cancel::sleep(std::time::Duration::from_millis(100)).await;
        }
        self.hold(data, id, what, after)
    }
}

/// Перевести ошибку ядра в текст для окна — и записать её в журнал лаунчера:
/// по нему потом разбираются сообщения об ошибках.
pub fn text<E: std::fmt::Display>(e: E) -> String {
    let text = e.to_string();
    tracing::warn!("{text}");
    text
}

/// Журнал лаунчера: `launcher.log` (большой при запуске уезжает в
/// `launcher.old.log`). Ядро пишет туда предупреждения, окно — ошибки команд.
fn start_log(dir: &std::path::Path) {
    use majorlauncher_core::report;
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    report::rotate(dir);
    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(report::LOG))
    else {
        return;
    };
    let _ = tracing_subscriber::fmt()
        .with_writer(Mutex::new(file))
        .with_ansi(false)
        .with_target(false)
        .with_max_level(tracing::Level::INFO)
        .try_init();
    std::panic::set_hook(Box::new(|info| tracing::error!("сбой лаунчера: {info}")));
    tracing::info!(
        "MajorLauncher {} запущен{}",
        majorlauncher_core::VERSION,
        if std::env::var_os("MAJORLAUNCHER_CONFIG_DIR").is_some() {
            " (проверочный экземпляр)"
        } else {
            ""
        }
    );
}

#[tauri::command]
fn core_version() -> &'static str {
    majorlauncher_core::VERSION
}

/// Тёмная ли тема приложений в Windows — до создания окна (у окна её ещё не
/// спросить). Нет значения в реестре — считаем тёмной.
fn system_dark() -> bool {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|key| key.get_value::<u32, _>("AppsUseLightTheme"))
        .map_or(true, |light| light == 0)
}

/// Покрасить окно в фон темы — он виден, пока интерфейс не нарисован
/// (при старте и на краях при изменении размера окна).
pub fn paint(window: &WebviewWindow, config: &Config) {
    let system_dark = window.theme().is_ok_and(|t| t == Theme::Dark);
    let [r, g, b] = config.appearance.background_rgb(system_dark);
    let _ = window.set_background_color(Some(Color(r, g, b, 255)));
}

/// Открыть окно лаунчера или показать уже открытое. Окно закрывается на
/// время игры и создаётся заново после неё.
pub fn open_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return Ok(window);
    }
    let state: State<AppState> = app.state();
    let [r, g, b] = state
        .config
        .lock()
        .unwrap()
        .get()
        .appearance
        .background_rgb(system_dark());
    // Окно создаётся здесь, а не в tauri.conf.json: так оно видимо и
    // покрашено в фон темы сразу, а WebView2 (около секунды на запуск)
    // подключается к нему следом — без ожидания и без белой вспышки.
    let builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
        .title("MajorLauncher")
        .inner_size(1280.0, 720.0)
        .min_inner_size(1024.0, 640.0)
        .center()
        .background_color(Color(r, g, b, 255))
        // «Вставить» в своём меню полей ввода (components/TextMenu.svelte):
        // без этого WebView2 спрашивал бы разрешение на чтение буфера обмена.
        .enable_clipboard_access()
        // Без GPU: 154 → 97 МБ (замер 03.10.2026). Интерфейсу из плиток
        // и кнопок видеокарта не нужна. 3D-скины рисуются без WebGL
        // (lib/skin3d.ts): с WebGL окно выходило за 150 МБ (этап 8).
        .additional_browser_args(
            // Для замеров памяти: свои флаги WebView2 (только проверочный экземпляр).
            &std::env::var("MAJORLAUNCHER_BROWSER_ARGS").unwrap_or_else(|_| BROWSER_ARGS.into()),
        )
        .visible(true);
    // Проверочный экземпляр — со своей папкой WebView2: если рядом открыт
    // лаунчер игрока с другими флагами браузера, общая папка не даёт окну
    // подняться.
    let builder = match std::env::var_os("MAJORLAUNCHER_CONFIG_DIR") {
        Some(dir) => builder.data_directory(std::path::PathBuf::from(dir).join("webview")),
        None => builder,
    };
    builder.build()
}

fn main() {
    let mut builder = tauri::Builder::default();
    // Второй запуск лаунчера не открывает вторую копию, а показывает эту —
    // в том числе во время игры, когда окна нет. Проверочный экземпляр со
    // своей папкой настроек (MAJORLAUNCHER_CONFIG_DIR) живёт отдельно.
    if std::env::var_os("MAJORLAUNCHER_CONFIG_DIR").is_none() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // Окно создаём из отдельного потока: в обработчике событий
            // WebView2 на Windows может зависнуть.
            let app = app.clone();
            std::thread::spawn(move || {
                let _ = open_window(&app);
            });
        }));
    }
    let app = builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // MAJORLAUNCHER_CONFIG_DIR — другая папка настроек (а с ней и папка
            // данных) для автоматических проверок: они не трогают данные игрока.
            let (config_dir, log_dir) = match std::env::var_os("MAJORLAUNCHER_CONFIG_DIR") {
                Some(dir) => (PathBuf::from(&dir), PathBuf::from(dir).join("logs")),
                None => (app.path().app_config_dir()?, app.path().app_log_dir()?),
            };
            start_log(&log_dir);
            let config = ConfigStore::load(config_dir.join("config.json"));
            // Свои настройки загрузок; не подошли (битый прокси) — обычные.
            let http = Downloader::new(config.get().downloads.options()).or_else(|e| {
                tracing::warn!("настройки загрузок не применились: {e}");
                Downloader::new(DownloadOptions::default())
            })?;
            snapshots::apply(&config.get().storage);
            let trash_days = u64::from(config.get().storage.trash_days);
            app.manage(AppState {
                config: Mutex::new(config),
                http,
                play: Mutex::new(play::PlayState::default()),
                relocation: Mutex::new(Relocation::default()),
                tasks: Mutex::new(tasks::Tasks::default()),
                data_moved: Mutex::new(None),
                updates: Mutex::new(updates::Updates::default()),
                launcher: Mutex::new(selfupdate::LauncherUpdate::default()),
                log_dir,
            });
            // Диск с данными сменил букву — найти папку до первого окна.
            let state: State<AppState> = app.state();
            let found = settings::locate_data(&state);
            *state.data_moved.lock().unwrap() = found.moved;
            open_window(app.handle())?;
            updates::start_background(app.handle().clone());

            // Корзина чистится от сборок старше 30 дней при каждом запуске.
            let state: State<AppState> = app.state();
            if let Ok(data) = state.data() {
                // В стороне от окна: в удалённой сборке десятки тысяч файлов.
                std::thread::spawn(move || {
                    let Ok(_hold) = busy::shared(&data, "очищается корзина") else {
                        return;
                    };
                    if let Err(e) = majorlauncher_core::Builds::new(data).purge_expired(trash_days)
                    {
                        tracing::warn!("корзина не очищена: {e}");
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            core_version,
            settings::get_config,
            settings::set_appearance,
            settings::set_game,
            settings::set_catalog,
            settings::set_downloads,
            settings::set_storage,
            settings::set_notices,
            settings::tutorial,
            catalog::catalog_search,
            catalog::catalog_categories,
            catalog::catalog_translate,
            catalog::modpack_install,
            catalog::mrpack_inspect,
            catalog::mrpack_import,
            catalog::catalog_project,
            catalog::catalog_versions,
            catalog::catalog_installed,
            catalog::catalog_plan,
            catalog::catalog_install,
            settings::system_memory,
            settings::data_dir_suggestion,
            settings::inspect_dir,
            settings::set_data_dir,
            settings::data_dir_check,
            settings::open_data_dir,
            settings::launcher_report,
            settings::data_size,
            settings::space_usage,
            settings::space_clean,
            settings::data_move_plan,
            settings::data_move,
            settings::data_move_cancel,
            settings::data_remove_old,
            settings::background_image,
            settings::set_background_image,
            settings::remove_background_image,
            accounts::accounts_list,
            accounts::account_set_default,
            accounts::account_add_offline,
            accounts::account_add_ely,
            accounts::account_remove,
            builds::versions_list,
            builds::loader_games,
            builds::loader_versions,
            builds::builds_list,
            builds::builds_broken,
            builds::builds_groups,
            builds::build_create,
            builds::build_update,
            builds::build_duplicate,
            builds::build_trash,
            builds::build_archive,
            builds::build_unarchive,
            builds::build_size,
            builds::build_open_folder,
            builds::build_cover,
            builds::build_set_cover,
            builds::build_remove_cover,
            builds::read_image,
            builds::group_add,
            builds::group_delete,
            builds::trash_list,
            builds::trash_restore,
            builds::trash_purge,
            content::build_files,
            content::build_set_enabled,
            content::build_remove_pack,
            content::build_add_files,
            content::build_worlds,
            content::build_logs,
            content::build_thumbnail,
            content::build_screenshot,
            content::build_open,
            content::stats_summary,
            game_options::options_get,
            game_options::options_set,
            game_options::options_set_shared,
            game_options::options_set_key,
            game_options::options_key_names,
            game_options::options_seed,
            game_options::worlds_check,
            game_options::build_copy_world,
            game_options::build_backup_world,
            game_options::library_list,
            game_options::library_add,
            game_options::library_set,
            game_options::library_mods,
            game_options::library_mods_add,
            game_options::library_mods_remove_unused,
            game_options::library_remove,
            play::build_play,
            play::build_verify,
            mods::mods_report,
            mods::mods_apply,
            mods::mods_remove,
            mods::mods_update,
            mods::mods_pin,
            play::play_status,
            play::play_cancel,
            play::play_restart,
            play::play_restart_cancel,
            snapshots::snapshots_list,
            snapshots::snapshot_take,
            snapshots::snapshot_restore,
            snapshots::snapshot_delete,
            upgrade::upgrade_plan,
            upgrade::upgrade_run,
            export::export_preview,
            export::export_build,
            importer::import_scan,
            importer::import_inspect,
            importer::import_guess,
            importer::import_run,
            optimize::hardware_info,
            optimize::set_optimize,
            optimize::open_power_settings,
            optimize::optimize_build,
            optimize::optimize_preview,
            optimize::optimize_advice,
            optimize::net_online,
            updates::updates_list,
            updates::updates_check,
            updates::set_updates,
            updates::pack_info,
            updates::pack_update,
            selfupdate::launcher_update_view,
            selfupdate::launcher_update_check,
            selfupdate::launcher_update_install,
            analyzer::problems_last,
            analyzer::problems_counts,
            analyzer::analyze_log,
            analyzer::open_driver_page,
            analyzer::rules_info,
            ai::set_ai,
            ai::ai_keys,
            ai::ai_set_key,
            ai::ai_models,
            ai::ai_used_today,
            ai::ai_preview,
            ai::ai_ask,
            servers::servers_list,
            servers::server_add,
            servers::server_edit,
            servers::server_remove,
            servers::server_move,
            servers::servers_ping,
            servers::server_choices,
            skins::skins_list,
            skins::skin_png,
            skins::skin_add_file,
            skins::skin_draw,
            skins::skin_lookup,
            skins::skin_texture,
            skins::skin_add_texture,
            skins::skin_add_url,
            skins::skin_rename,
            skins::skin_set_slim,
            skins::skin_remove,
            skins::skin_export,
            skins::skin_catalog,
            skins::set_skins,
            skins::skin_edit,
            skins::skin_stop_watch,
            skins::skin_reveal,
            skins::skin_worn,
            skins::skin_wear,
            skins::skin_loader_builds,
            skins::skin_cape,
            skins::skin_cape_set,
            tasks::tasks_list,
            content::build_screenshot_full,
            content::build_trash_screenshot,
            content::build_log_text,
            content::build_reveal,
            tasks::tasks_clear,
        ])
        .build(tauri::generate_context!())
        .expect("не удалось запустить окно MajorLauncher");

    app.run(|app, event| {
        let game_alive = || app.state::<AppState>().play.lock().unwrap().game_alive();
        match event {
            // Окно закрылось, пока идёт игра (его закрыли мы или игрок): лаунчер
            // остаётся маленьким фоновым процессом — досчитать время и открыть
            // окно, когда игра закроется.
            RunEvent::ExitRequested {
                api, code: None, ..
            } if game_alive() => api.prevent_exit(),
            // Подстраховка: окна нет и игры нет — выходим сами. Иначе невидимый
            // процесс перехватывал бы следующие запуски лаунчера.
            RunEvent::WindowEvent {
                label,
                event: WindowEvent::Destroyed,
                ..
            } if label == "main" && !game_alive() => app.exit(0),
            _ => {}
        }
    });
}
