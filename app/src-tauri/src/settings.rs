//! Настройки: оформление, запуск игры, папка данных.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use majorlauncher_core::datadir::{self, DirCheck, Located};
use majorlauncher_core::relocate::{self, Method, Plan};
use majorlauncher_core::space::{self, Space, What};
use majorlauncher_core::{
    Appearance, CatalogSettings, Config, DownloadSettings, GameSettings, NoticeSettings,
    StorageSettings, busy, content, system,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_opener::OpenerExt;

use crate::builds::blocking;
use crate::play::Phase;
use crate::{AppState, CmdResult, paint, text};

#[tauri::command]
pub fn get_config(state: State<AppState>) -> Config {
    state.config.lock().unwrap().get().clone()
}

#[tauri::command]
pub fn set_appearance(
    window: WebviewWindow,
    state: State<AppState>,
    appearance: Appearance,
) -> CmdResult<Config> {
    let mut config = state.config.lock().unwrap();
    config.set_appearance(appearance).map_err(text)?;
    paint(&window, config.get());
    Ok(config.get().clone())
}

#[tauri::command]
pub fn set_catalog(state: State<AppState>, catalog: CatalogSettings) -> CmdResult<Config> {
    let mut config = state.config.lock().unwrap();
    config.set_catalog(catalog).map_err(text)?;
    Ok(config.get().clone())
}

/// Что игрок сделал с обучением (раздел 6.4 ТЗ).
#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "action")]
pub enum TutorialAction {
    /// Мастер первого запуска пройден; `tutorial` — согласился ли на обучение.
    Finish {
        tutorial: bool,
    },
    /// Подсказки раздела показаны или пропущены.
    Seen {
        id: String,
    },
    Restart,
    Stop,
    HideOffer,
}

#[tauri::command]
pub fn tutorial(state: State<AppState>, action: TutorialAction) -> CmdResult<Config> {
    let mut config = state.config.lock().unwrap();
    match action {
        TutorialAction::Finish { tutorial } => config.finish_onboarding(tutorial),
        TutorialAction::Seen { id } => config.tour_seen(&id),
        TutorialAction::Restart => config.restart_tutorial(),
        TutorialAction::Stop => config.stop_tutorial(),
        TutorialAction::HideOffer => config.hide_tutorial_offer(),
    }
    .map_err(text)?;
    Ok(config.get().clone())
}

/// «Настройки → Загрузки»: сразу к следующим запросам. Неверный прокси — ошибка,
/// и настройки не меняются.
#[tauri::command]
pub fn set_downloads(state: State<AppState>, downloads: DownloadSettings) -> CmdResult<Config> {
    state.http.reconfigure(downloads.options()).map_err(text)?;
    let mut config = state.config.lock().unwrap();
    config.set_downloads(downloads).map_err(text)?;
    Ok(config.get().clone())
}

#[tauri::command]
pub fn set_storage(state: State<AppState>, storage: StorageSettings) -> CmdResult<Config> {
    let mut config = state.config.lock().unwrap();
    config.set_storage(storage).map_err(text)?;
    crate::snapshots::apply(&config.get().storage);
    Ok(config.get().clone())
}

#[tauri::command]
pub fn set_notices(state: State<AppState>, notices: NoticeSettings) -> CmdResult<Config> {
    let mut config = state.config.lock().unwrap();
    config.set_notices(notices).map_err(text)?;
    Ok(config.get().clone())
}

#[tauri::command]
pub fn set_game(state: State<AppState>, game: GameSettings) -> CmdResult<Config> {
    let mut config = state.config.lock().unwrap();
    config.set_game(game).map_err(text)?;
    Ok(config.get().clone())
}

#[derive(Serialize)]
pub struct Memory {
    total_mb: Option<u64>,
    /// Сколько даст режим «авто».
    auto_mb: u32,
}

/// Объём ОЗУ и память «авто» — для ползунка памяти.
#[tauri::command]
pub fn system_memory() -> Memory {
    let total_mb = system::total_ram_mb();
    Memory {
        total_mb,
        auto_mb: system::auto_memory_mb(total_mb),
    }
}

/// Куда предложить положить папку данных при первом запуске — с проверкой.
#[tauri::command]
pub async fn data_dir_suggestion() -> DirCheck {
    tauri::async_runtime::spawn_blocking(|| datadir::inspect(&datadir::suggest()))
        .await
        .expect("проверка папки не паникует")
}

#[tauri::command]
pub async fn inspect_dir(path: String) -> DirCheck {
    tauri::async_runtime::spawn_blocking(move || datadir::inspect(&PathBuf::from(path)))
        .await
        .expect("проверка папки не паникует")
}

#[tauri::command]
pub fn set_data_dir(state: State<AppState>, path: String) -> CmdResult<Config> {
    let mut config = state.config.lock().unwrap();
    config.set_data_dir(PathBuf::from(path)).map_err(text)?;
    Ok(config.get().clone())
}

/// Папка данных при запуске окна.
#[derive(Debug, Clone, Default, Serialize)]
pub struct DataStatus {
    /// Папки нет ни по сохранённому пути, ни на других дисках — путь, где её ждали.
    pub missing: Option<String>,
    /// Диск сменил букву: откуда и куда перешёл путь.
    pub moved: Option<(String, String)>,
    /// Файл настроек был испорчен — что лаунчер с этим сделал.
    pub notice: Option<String>,
}

/// Найти папку данных, если по сохранённому пути её нет (диск сменил букву).
pub fn locate_data(state: &AppState) -> DataStatus {
    if state.relocating() {
        return DataStatus::default();
    }
    let mut config = state.config.lock().unwrap();
    let saved = config.get().data_dir.clone();
    match (config.locate_data_dir(), saved) {
        (Located::Moved(to), Some(from)) => {
            // Кэш проверенных файлов хранит полные пути — переводим на новую букву.
            relocate::rebase_cache(&from, &to);
            DataStatus {
                moved: Some((from.display().to_string(), to.display().to_string())),
                ..DataStatus::default()
            }
        }
        (Located::Missing, Some(saved)) => DataStatus {
            missing: Some(saved.display().to_string()),
            ..DataStatus::default()
        },
        _ => DataStatus::default(),
    }
}

/// Проверить папку данных: окно спрашивает при открытии и по кнопке
/// «Проверить снова». Перенос пути и поломка настроек сообщаются один раз.
#[tauri::command]
pub async fn data_dir_check(app: AppHandle) -> CmdResult<DataStatus> {
    blocking(move || {
        let state = app.state::<AppState>();
        let mut status = locate_data(&state);
        let earlier = state.data_moved.lock().unwrap().take();
        status.moved = status.moved.or(earlier);
        status.notice = state.config.lock().unwrap().take_notice();
        Ok(status)
    })
    .await
}

/// «Собрать логи лаунчера»: zip для сообщения об ошибке — туда, куда выбрал
/// игрок; после этого архив показывается в проводнике.
#[tauri::command]
pub async fn launcher_report(
    app: AppHandle,
    path: String,
) -> CmdResult<majorlauncher_core::report::Collected> {
    let out = PathBuf::from(path);
    let done = blocking({
        let app = app.clone();
        let out = out.clone();
        move || {
            let state = app.state::<AppState>();
            let config = state.config.lock().unwrap().get().clone();
            let data = state.data().ok();
            majorlauncher_core::report::collect(&out, &state.log_dir, &config, data.as_ref())
                .map_err(text)
        }
    })
    .await?;
    let _ = app.opener().reveal_item_in_dir(&out);
    Ok(done)
}

/// Открыть папку данных в проводнике. Путь знает ядро, окно его не передаёт.
#[tauri::command]
pub fn open_data_dir(app: AppHandle, state: State<AppState>) -> CmdResult<()> {
    let data = state.data()?;
    app.opener()
        .open_path(data.root().display().to_string(), None::<&str>)
        .map_err(text)
}

/// Картинка фона окна (data URL) или `None`.
#[tauri::command]
pub fn background_image(state: State<AppState>) -> Option<String> {
    let jpeg = state.config.lock().unwrap().background()?;
    Some(format!("data:image/jpeg;base64,{}", STANDARD.encode(jpeg)))
}

/// Поставить картинку фона. Ядро уменьшает её под экран `width×height`.
#[tauri::command]
pub async fn set_background_image(
    state: State<'_, AppState>,
    path: String,
    width: u32,
    height: u32,
) -> CmdResult<Config> {
    let jpeg = blocking(move || content::background(Path::new(&path), width, height).map_err(text))
        .await?;
    let mut config = state.config.lock().unwrap();
    config.set_background(&jpeg).map_err(text)?;
    Ok(config.get().clone())
}

#[tauri::command]
pub fn remove_background_image(state: State<AppState>) -> CmdResult<Config> {
    let mut config = state.config.lock().unwrap();
    config.remove_background().map_err(text)?;
    Ok(config.get().clone())
}

/// Текущая папка данных — даже когда она не выбрана, это ошибка.
fn current_dir(state: &AppState) -> CmdResult<PathBuf> {
    Ok(state.data()?.root().to_path_buf())
}

/// Сколько занимает папка данных, байт.
#[tauri::command]
pub async fn data_size(state: State<'_, AppState>) -> CmdResult<u64> {
    let dir = current_dir(&state)?;
    blocking(move || Ok(relocate::size(&dir))).await
}

/// На что ушло место и что можно удалить.
#[tauri::command]
pub async fn space_usage(state: State<'_, AppState>) -> CmdResult<Space> {
    let data = state.data()?;
    blocking(move || space::usage(&data).map_err(text)).await
}

/// Удалить ненужное. Возвращает, сколько места вернулось.
#[tauri::command]
pub async fn space_clean(state: State<'_, AppState>, what: What) -> CmdResult<u64> {
    let data = state.data()?;
    // Версия или мод, которые сейчас ставятся, ещё ни в одной сборке.
    let _alone = busy::alone(&data, "освобождается место").map_err(text)?;
    blocking(move || space::clean(&data, what).map_err(text)).await
}

/// Что будет при переносе в выбранную папку: тот же диск или копия, хватит ли места.
#[tauri::command]
pub async fn data_move_plan(
    state: State<'_, AppState>,
    path: String,
    size: u64,
) -> CmdResult<Plan> {
    let from = current_dir(&state)?;
    blocking(move || {
        let to = relocate::target(Path::new(path.trim()));
        Ok(relocate::plan(&from, &to, size))
    })
    .await
}

#[derive(Serialize)]
pub struct Moved {
    method: Method,
    /// Где остались старые данные (после копии на другой диск).
    old: Option<String>,
    old_size: u64,
}

/// Перенести папку данных. Прогресс — событием `data-move`.
#[tauri::command]
pub async fn data_move(app: AppHandle, state: State<'_, AppState>, to: String) -> CmdResult<Moved> {
    let data = state.data()?;
    let from = data.root().to_path_buf();
    let to = PathBuf::from(to.trim());
    // Установка, обновление, архив: всё, что пишет в папку данных, должно
    // закончиться, а новое до конца переноса не начнётся.
    let _alone = busy::alone(&data, "идёт перенос папки данных").map_err(text)?;
    let cancel = {
        let mut r = state.relocation.lock().unwrap();
        if r.active {
            return Err("перенос уже идёт".into());
        }
        r.active = true;
        r.old = None;
        r.cancel = Arc::new(AtomicBool::new(false));
        r.cancel.clone()
    };
    // Игра проверяется после пометки «идёт перенос»: запуск проверяет
    // перенос под замком игры, и одновременно они не начнутся.
    if state.play.lock().unwrap().status.phase != Phase::Idle {
        state.relocation.lock().unwrap().active = false;
        return Err("сначала закройте игру и дождитесь конца загрузки".into());
    }

    let events = app.clone();
    let (src, dst) = (from.clone(), to.clone());
    let result = blocking(move || {
        let mut last: Option<Instant> = None;
        relocate::relocate(&src, &dst, &cancel, &mut |p| {
            // Окну хватает десяти обновлений в секунду.
            if last.is_none_or(|t| t.elapsed() >= Duration::from_millis(100)) || p.done == p.total {
                last = Some(Instant::now());
                let _ = events.emit("data-move", p);
            }
        })
        .map_err(text)
    })
    .await;
    // Пока шло копирование, Проводник мог не дождаться значка ярлыка лаунчера.
    majorlauncher_core::system::refresh_icons();

    let state = app.state::<AppState>();
    let finish = |old: Option<PathBuf>| {
        let mut r = state.relocation.lock().unwrap();
        r.active = false;
        r.old = old;
    };
    let method = match result {
        Ok(method) => method,
        Err(e) => {
            finish(None);
            return Err(e);
        }
    };
    // Данные уже на новом месте — запоминаем его. Если даже это не вышло,
    // возвращаем как было, чтобы лаунчер не смотрел в пустоту.
    if let Err(e) = state.config.lock().unwrap().set_data_dir(to.clone()) {
        match method {
            Method::Renamed => {
                let _ = std::fs::rename(&to, &from);
            }
            Method::Copied => {
                let _ = std::fs::remove_dir_all(&to);
            }
        }
        finish(None);
        return Err(format!(
            "не удалось сохранить новый путь, всё возвращено как было: {e}"
        ));
    }
    let old = (method == Method::Copied).then_some(from);
    let old_size = match &old {
        Some(dir) => {
            let dir = dir.clone();
            blocking(move || Ok(relocate::size(&dir)))
                .await
                .unwrap_or(0)
        }
        None => 0,
    };
    let moved = Moved {
        method,
        old: old.as_ref().map(|p| p.display().to_string()),
        old_size,
    };
    finish(old);
    Ok(moved)
}

#[tauri::command]
pub fn data_move_cancel(state: State<AppState>) {
    state
        .relocation
        .lock()
        .unwrap()
        .cancel
        .store(true, Ordering::Relaxed);
}

/// Удалить старую папку после копирования — по кнопке игрока. Путь знает
/// только лаунчер: окно не может попросить удалить что-то другое.
#[tauri::command]
pub async fn data_remove_old(state: State<'_, AppState>) -> CmdResult<()> {
    let old = state
        .relocation
        .lock()
        .unwrap()
        .old
        .clone()
        .ok_or("старой папки нет")?;
    let current = current_dir(&state)?;
    blocking(move || relocate::remove_old(&old, &current).map_err(text)).await?;
    state.relocation.lock().unwrap().old = None;
    Ok(())
}
