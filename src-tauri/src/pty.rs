use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;

use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use tauri::ipc::{Channel, Response};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use uuid::Uuid;

use crate::prompt;
use crate::settings::SettingsState;
use crate::suggest::Style;

struct TerminalSession {
    /// The window whose page opened it; its shells end when it closes.
    window: String,
    writer: Mutex<Box<dyn Write + Send>>,
    master: Box<dyn MasterPty + Send>,
    child: Mutex<Box<dyn portable_pty::Child + Send + Sync>>,
    /// How the shell quotes, for suggestions.
    style: Style,
    /// The aliases it was started with, suggested along with commands.
    aliases: Arc<[String]>,
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
        }
    }
}

#[derive(Clone, Default)]
pub struct TerminalState {
    sessions: Arc<Mutex<HashMap<String, TerminalSession>>>,
}

/// The user's login shell from the password database. Apps opened from
/// Finder or a Linux desktop launcher don't always get $SHELL, so this is the
/// reliable answer on Unix.
#[cfg(unix)]
fn passwd_shell() -> Option<String> {
    use std::ffi::CStr;
    // SAFETY: getpwuid returns a pointer into static storage or null; the
    // shell string is copied out before anything else can call it.
    unsafe {
        let entry = libc::getpwuid(libc::getuid());
        if entry.is_null() || (*entry).pw_shell.is_null() {
            return None;
        }
        let shell = CStr::from_ptr((*entry).pw_shell)
            .to_string_lossy()
            .into_owned();
        (!shell.trim().is_empty()).then_some(shell)
    }
}

/// The first of `names` found on PATH.
#[cfg(windows)]
fn find_on_path(names: &[&str]) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    names.iter().find_map(|name| {
        std::env::split_paths(&path)
            .map(|dir| dir.join(name))
            .find(|candidate| candidate.is_file())
            .map(|found| found.to_string_lossy().into_owned())
    })
}

#[cfg(unix)]
fn default_shell() -> String {
    std::env::var("SHELL")
        .ok()
        .filter(|shell| !shell.trim().is_empty())
        .or_else(passwd_shell)
        .unwrap_or_else(|| {
            if cfg!(target_os = "macos") {
                "/bin/zsh".into()
            } else {
                "/bin/sh".into()
            }
        })
}

/// PowerShell 7 if it's installed, else Windows PowerShell, else cmd.
#[cfg(windows)]
fn default_shell() -> String {
    find_on_path(&["pwsh.exe", "powershell.exe"])
        .or_else(|| std::env::var("COMSPEC").ok())
        .unwrap_or_else(|| "cmd.exe".into())
}

/// The shell new tabs start when Settings names none.
pub(crate) fn login_shell() -> String {
    default_shell()
}

/// The shell new tabs start when Settings names none, for the Default shell placeholder.
#[tauri::command]
pub fn default_shell_path() -> String {
    login_shell()
}

fn lock_sessions(
    state: &TerminalState,
) -> Result<std::sync::MutexGuard<'_, HashMap<String, TerminalSession>>, String> {
    state
        .sessions
        .lock()
        .map_err(|_| "Could not lock terminal sessions.".to_string())
}

fn pty_size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows: rows.max(2),
        cols: cols.max(20),
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// Turns `~` and `~/…` into paths under the home folder.
fn expand_home(path: &str, home: Option<&PathBuf>) -> Option<PathBuf> {
    let path = path.trim();
    if path.is_empty() {
        return None;
    }
    if path == "~" {
        return home.cloned();
    }
    match path.strip_prefix("~/") {
        Some(rest) => home.map(|home| home.join(rest)),
        None => Some(PathBuf::from(path)),
    }
}

/// The folder a new tab starts in: the one asked for, else the Starting
/// directory setting, else home. Each is skipped when it is not a folder.
fn start_dir(app: &AppHandle, cwd: Option<String>, configured: &str) -> Option<PathBuf> {
    let home = app.path().home_dir().ok();
    cwd.as_deref()
        .into_iter()
        .chain(std::iter::once(configured))
        .filter_map(|path| expand_home(path, home.as_ref()))
        .find(|path| path.is_dir())
        .or(home)
}

/// Starts a shell in a new pseudo-terminal. Output streams back as raw bytes
/// on `on_data` (xterm decodes UTF-8 across chunk boundaries itself), and
/// `on_exit` fires once when the shell goes away.
/* Each argument is a separate IPC parameter from the page, so the count is the API. */
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn open_terminal(
    app: AppHandle,
    window: WebviewWindow,
    state: State<TerminalState>,
    cols: u16,
    rows: u16,
    shell: Option<String>,
    cwd: Option<String>,
    on_data: Channel<Response>,
    on_exit: Channel<()>,
) -> Result<String, String> {
    let pair = native_pty_system()
        .openpty(pty_size(cols, rows))
        .map_err(|err| format!("Could not open a terminal: {err}"))?;

    let shell = shell
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(default_shell);
    let mut cmd = CommandBuilder::new(&shell);
    let (dispatch_prompt, type_below_prompt, suggestions, start_directory, aliases) = app
        .state::<SettingsState>()
        .0
        .lock()
        .map(|settings| {
            (
                settings.dispatch_prompt,
                settings.type_below_prompt,
                settings.suggestions,
                settings.start_directory.clone(),
                crate::aliases::flatten(&settings.alias_groups),
            )
        })
        .unwrap_or_else(|_| (true, true, true, String::new(), Vec::new()));
    prompt::configure(
        &app,
        &mut cmd,
        &shell,
        dispatch_prompt,
        suggestions,
        &aliases,
    );
    /* Read once by the Dispatch prompt scripts, which then unset it. */
    if dispatch_prompt && !type_below_prompt {
        cmd.env("DISPATCH_PROMPT_INLINE", "1");
    }
    if let Some(dir) = start_dir(&app, cwd, &start_directory) {
        cmd.cwd(dir);
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.env("TERM_PROGRAM", "Dispatch");
    cmd.env(
        "TERM_PROGRAM_VERSION",
        app.package_info().version.to_string(),
    );
    /* Apps opened from Finder get no locale, which breaks Unicode in the shell. */
    #[cfg(unix)]
    if std::env::var_os("LANG").is_none() {
        cmd.env("LANG", "en_US.UTF-8");
    }

    let child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|err| format!("Could not start {shell}: {err}"))?;
    drop(pair.slave);
    let mut reader = pair
        .master
        .try_clone_reader()
        .map_err(|err| format!("Could not read from the terminal: {err}"))?;
    let writer = pair
        .master
        .take_writer()
        .map_err(|err| format!("Could not write to the terminal: {err}"))?;

    let id = Uuid::new_v4().to_string();
    lock_sessions(&state)?.insert(
        id.clone(),
        TerminalSession {
            window: window.label().to_string(),
            writer: Mutex::new(writer),
            master: pair.master,
            child: Mutex::new(child),
            style: Style::for_shell(&shell),
            aliases: crate::aliases::names(&aliases).into(),
        },
    );

    let session_id = id.clone();
    let sessions = state.sessions.clone();
    let app_handle = app.clone();
    thread::spawn(move || {
        let mut buf = [0u8; 16 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if on_data.send(Response::new(buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
            }
        }
        if let Ok(mut map) = sessions.lock() {
            map.remove(&session_id);
        }
        crate::git::remove_session(&app_handle, &session_id);
        let _ = on_exit.send(());
    });

    Ok(id)
}

#[tauri::command]
pub fn write_terminal(state: State<TerminalState>, id: String, data: String) -> Result<(), String> {
    let sessions = lock_sessions(&state)?;
    let session = sessions
        .get(&id)
        .ok_or_else(|| "Terminal is not open.".to_string())?;
    let mut writer = session
        .writer
        .lock()
        .map_err(|_| "Could not lock the terminal writer.".to_string())?;
    writer
        .write_all(data.as_bytes())
        .and_then(|_| writer.flush())
        .map_err(|err| format!("Could not write to the terminal: {err}"))
}

#[tauri::command]
pub fn resize_terminal(
    state: State<TerminalState>,
    id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    let sessions = lock_sessions(&state)?;
    let session = sessions
        .get(&id)
        .ok_or_else(|| "Terminal is not open.".to_string())?;
    session
        .master
        .resize(pty_size(cols, rows))
        .map_err(|err| format!("Could not resize the terminal: {err}"))
}

#[tauri::command]
pub fn close_terminal(
    app: AppHandle,
    state: State<TerminalState>,
    id: String,
) -> Result<(), String> {
    lock_sessions(&state)?.remove(&id);
    crate::git::remove_session(&app, &id);
    Ok(())
}

/// Ends the shells of a window that has closed. Dropping a session kills its shell.
pub fn close_window_terminals(app: &AppHandle, window: &str) {
    let state = app.state::<TerminalState>();
    let (ids, closed): (Vec<String>, Vec<TerminalSession>) = match lock_sessions(&state) {
        Ok(mut sessions) => {
            let ids: Vec<String> = sessions
                .iter()
                .filter(|(_, session)| session.window == window)
                .map(|(id, _)| id.clone())
                .collect();
            let closed = ids.iter().filter_map(|id| sessions.remove(id)).collect();
            (ids, closed)
        }
        Err(_) => return,
    };
    for id in &ids {
        crate::git::remove_session(app, id);
    }
    /* Killed outside the lock. */
    drop(closed);
}

/// How terminal `id`'s shell quotes, its process id, and its aliases, for suggestions.
pub fn session_shell(
    state: &TerminalState,
    id: &str,
) -> Option<(Style, Option<u32>, Arc<[String]>)> {
    let sessions = lock_sessions(state).ok()?;
    let session = sessions.get(id)?;
    let pid = session.child.lock().ok()?.process_id();
    Some((session.style, pid, session.aliases.clone()))
}

/// The folder a process is in, read from the system.
#[cfg(target_os = "macos")]
pub fn process_cwd(pid: u32) -> Option<PathBuf> {
    use std::ffi::CStr;
    use std::mem::{size_of, MaybeUninit};
    let mut info = MaybeUninit::<libc::proc_vnodepathinfo>::zeroed();
    let size = size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    // SAFETY: proc_pidinfo writes at most `size` bytes into `info` and
    // returns how many it wrote; the struct is only read when it filled it.
    let written = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    // SAFETY: filled in above. vip_path is a NUL-terminated path split into
    // rows of 32 only for old compilers; it is one contiguous buffer.
    let path = unsafe {
        let info = info.assume_init();
        let bytes = std::slice::from_raw_parts(
            info.pvi_cdir.vip_path.as_ptr().cast::<u8>(),
            size_of_val(&info.pvi_cdir.vip_path),
        );
        CStr::from_bytes_until_nul(bytes)
            .ok()?
            .to_string_lossy()
            .into_owned()
    };
    (!path.is_empty()).then(|| PathBuf::from(path))
}

#[cfg(target_os = "linux")]
pub fn process_cwd(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn process_cwd(_pid: u32) -> Option<PathBuf> {
    None
}

/// The folder a terminal's shell is in now, so a split can open there too.
/// None when it can't be told (the shell has gone, or on Windows).
#[tauri::command]
pub fn terminal_cwd(state: State<TerminalState>, id: String) -> Result<Option<String>, String> {
    let pid = {
        let sessions = lock_sessions(&state)?;
        let Some(session) = sessions.get(&id) else {
            return Ok(None);
        };
        let child = session
            .child
            .lock()
            .map_err(|_| "Could not lock the terminal.".to_string())?;
        child.process_id()
    };
    Ok(pid
        .and_then(process_cwd)
        .filter(|dir| dir.is_dir())
        .map(|dir| dir.to_string_lossy().into_owned()))
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::process_cwd;

    #[test]
    fn reads_own_working_directory() {
        let expected = std::env::current_dir().unwrap().canonicalize().unwrap();
        let found = process_cwd(std::process::id())
            .unwrap()
            .canonicalize()
            .unwrap();
        assert_eq!(found, expected);
    }
}
