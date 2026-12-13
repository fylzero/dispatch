//! Watches the git repositories open in terminal panes and tells the page when
//! a repo's branch or changed-file count changes, so idle panes on the same
//! repo stay in sync (including when something changes in another app).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

pub const GIT_STATUS_EVENT: &str = "git-status-changed";

/// Coalesces rapid bursts inside `.git` (e.g. `index.lock` + `HEAD` + `index`).
const FS_DEBOUNCE: Duration = Duration::from_millis(150);
/// Short debounce for command completion and window focus.
const TRIGGER_DEBOUNCE: Duration = Duration::from_millis(50);

#[derive(Clone, Debug, PartialEq, Eq)]
struct GitStatus {
    branch: String,
    changes: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct GitStatusEvent {
    pub sessions: Vec<String>,
    pub branch: String,
    pub changes: Option<usize>,
}

enum Msg {
    SetCwd { session_id: String, cwd: String },
    RemoveSession { session_id: String },
    RefreshSession { session_id: String },
    RefreshAll,
    FsChanged { git_dir: PathBuf },
}

struct RepoEntry {
    git_dir: PathBuf,
    sessions: HashSet<String>,
    last_status: Option<GitStatus>,
}

/// Manages a background thread that tracks which sessions sit in which git
/// repositories, watches each repo's `.git` metadata directory non-recursively,
/// and emits `git-status-changed` when `(branch, changes)` changes.
#[derive(Clone)]
pub struct GitState {
    tx: Sender<Msg>,
}

impl GitState {
    pub fn start(app: AppHandle) -> Self {
        let (tx, rx) = mpsc::channel();
        let fs_tx = tx.clone();
        thread::spawn(move || worker_loop(app, rx, fs_tx));
        Self { tx }
    }

    pub fn remove_session(&self, session_id: &str) {
        let _ = self.tx.send(Msg::RemoveSession {
            session_id: session_id.to_string(),
        });
    }

    pub fn refresh_all(&self) {
        let _ = self.tx.send(Msg::RefreshAll);
    }
}

/// Updates the folder a terminal session is in so Dispatch watches its git repo.
#[tauri::command]
pub fn watch_git_cwd(state: State<GitState>, id: String, cwd: String) {
    let _ = state.tx.send(Msg::SetCwd {
        session_id: id,
        cwd,
    });
}

/// Re-checks the git repo of `id` (e.g. after a command finishes) so sibling
/// panes in the same repo pick up working-tree changes too.
#[tauri::command]
pub fn refresh_git_repo(state: State<GitState>, id: String) {
    let _ = state.tx.send(Msg::RefreshSession { session_id: id });
}

/// Convenience helper for `pty` / `lib` when a session closes.
pub fn remove_session(app: &AppHandle, session_id: &str) {
    if let Some(state) = app.try_state::<GitState>() {
        state.remove_session(session_id);
    }
}

/// Convenience helper for `lib` when a window regains focus.
pub fn refresh_all(app: &AppHandle) {
    if let Some(state) = app.try_state::<GitState>() {
        state.refresh_all();
    }
}

fn worker_loop(app: AppHandle, rx: mpsc::Receiver<Msg>, fs_tx: Sender<Msg>) {
    let mut watcher = make_watcher(fs_tx);
    let mut session_roots: HashMap<String, PathBuf> = HashMap::new();
    let mut repos: HashMap<PathBuf, RepoEntry> = HashMap::new();
    let mut git_dir_roots: HashMap<PathBuf, HashSet<PathBuf>> = HashMap::new();
    let mut pending: HashMap<PathBuf, Instant> = HashMap::new();

    loop {
        let next_deadline = pending.values().min().copied();
        let msg = match next_deadline {
            Some(deadline) => {
                let wait = deadline.saturating_duration_since(Instant::now());
                match rx.recv_timeout(wait) {
                    Ok(msg) => Some(msg),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            None => match rx.recv() {
                Ok(msg) => Some(msg),
                Err(_) => break,
            },
        };

        if let Some(msg) = msg {
            handle_msg(
                msg,
                &mut watcher,
                &mut session_roots,
                &mut repos,
                &mut git_dir_roots,
                &mut pending,
            );
        }

        let now = Instant::now();
        let ready: Vec<PathBuf> = pending
            .iter()
            .filter(|(_, &due)| due <= now)
            .map(|(root, _)| root.clone())
            .collect();
        for root in ready {
            pending.remove(&root);
            check_repo(&app, &root, &mut repos);
        }
    }
}

fn handle_msg(
    msg: Msg,
    watcher: &mut Option<RecommendedWatcher>,
    session_roots: &mut HashMap<String, PathBuf>,
    repos: &mut HashMap<PathBuf, RepoEntry>,
    git_dir_roots: &mut HashMap<PathBuf, HashSet<PathBuf>>,
    pending: &mut HashMap<PathBuf, Instant>,
) {
    match msg {
        Msg::SetCwd { session_id, cwd } => {
            let resolved = resolve_git_repo(Path::new(&cwd));
            if let Some((ref new_root, _)) = resolved {
                if session_roots.get(&session_id) == Some(new_root) {
                    return;
                }
            }
            detach_session(
                &session_id,
                watcher,
                session_roots,
                repos,
                git_dir_roots,
                pending,
            );
            if let Some((root, git_dir)) = resolved {
                session_roots.insert(session_id.clone(), root.clone());
                let entry = repos.entry(root.clone()).or_insert_with(|| RepoEntry {
                    git_dir: git_dir.clone(),
                    sessions: HashSet::new(),
                    last_status: None,
                });
                entry.sessions.insert(session_id);
                let roots_for_dir = git_dir_roots.entry(git_dir.clone()).or_default();
                let first_watch = roots_for_dir.is_empty();
                roots_for_dir.insert(root);
                if first_watch {
                    if let Some(w) = watcher.as_mut() {
                        let _ = w.watch(&git_dir, RecursiveMode::NonRecursive);
                    }
                }
            }
        }
        Msg::RemoveSession { session_id } => {
            detach_session(
                &session_id,
                watcher,
                session_roots,
                repos,
                git_dir_roots,
                pending,
            );
        }
        Msg::RefreshSession { session_id } => {
            if let Some(root) = session_roots.get(&session_id) {
                schedule(pending, root, TRIGGER_DEBOUNCE);
            }
        }
        Msg::RefreshAll => {
            for root in repos.keys() {
                schedule(pending, root, TRIGGER_DEBOUNCE);
            }
        }
        Msg::FsChanged { git_dir } => {
            if let Some(roots) = git_dir_roots.get(&git_dir) {
                for root in roots {
                    schedule(pending, root, FS_DEBOUNCE);
                }
            }
        }
    }
}

fn schedule(pending: &mut HashMap<PathBuf, Instant>, root: &Path, delay: Duration) {
    let due = Instant::now() + delay;
    pending
        .entry(root.to_path_buf())
        .and_modify(|existing| {
            if due > *existing {
                *existing = due;
            }
        })
        .or_insert(due);
}

fn detach_session(
    session_id: &str,
    watcher: &mut Option<RecommendedWatcher>,
    session_roots: &mut HashMap<String, PathBuf>,
    repos: &mut HashMap<PathBuf, RepoEntry>,
    git_dir_roots: &mut HashMap<PathBuf, HashSet<PathBuf>>,
    pending: &mut HashMap<PathBuf, Instant>,
) {
    let Some(old_root) = session_roots.remove(session_id) else {
        return;
    };
    let remove_repo = match repos.get_mut(&old_root) {
        Some(entry) => {
            entry.sessions.remove(session_id);
            entry.sessions.is_empty()
        }
        None => false,
    };
    if remove_repo {
        pending.remove(&old_root);
        if let Some(entry) = repos.remove(&old_root) {
            if let Some(roots) = git_dir_roots.get_mut(&entry.git_dir) {
                roots.remove(&old_root);
                if roots.is_empty() {
                    git_dir_roots.remove(&entry.git_dir);
                    if let Some(w) = watcher.as_mut() {
                        let _ = w.unwatch(&entry.git_dir);
                    }
                }
            }
        }
    }
}

fn check_repo(app: &AppHandle, root: &Path, repos: &mut HashMap<PathBuf, RepoEntry>) {
    let Some(entry) = repos.get_mut(root) else {
        return;
    };
    if entry.sessions.is_empty() {
        return;
    }
    let next = read_git_status(root);
    if next == entry.last_status {
        return;
    }
    entry.last_status = next.clone();
    let payload = match next {
        Some(status) => GitStatusEvent {
            sessions: entry.sessions.iter().cloned().collect(),
            branch: status.branch,
            changes: Some(status.changes),
        },
        None => GitStatusEvent {
            sessions: entry.sessions.iter().cloned().collect(),
            branch: String::new(),
            changes: None,
        },
    };
    let _ = app.emit(GIT_STATUS_EVENT, payload);
}

fn make_watcher(fs_tx: Sender<Msg>) -> Option<RecommendedWatcher> {
    notify::recommended_watcher(move |res: notify::Result<Event>| {
        let Ok(event) = res else { return };
        /* Ignore pure reads so `git status` itself never re-triggers the watcher. */
        if matches!(event.kind, EventKind::Access(_)) {
            return;
        }
        let mut dirs: HashSet<PathBuf> = HashSet::new();
        for path in event.paths {
            /* Skip transient `.lock` files; the final rename/write fires right after. */
            if path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext == "lock")
            {
                continue;
            }
            if let Some(parent) = path.parent() {
                dirs.insert(parent.to_path_buf());
            }
            if path.is_dir() {
                dirs.insert(path);
            }
        }
        for git_dir in dirs {
            let _ = fs_tx.send(Msg::FsChanged { git_dir });
        }
    })
    .ok()
}

/// Walks up from `cwd` to find the enclosing git worktree root and its `.git`
/// metadata directory (handling both standard repos and linked worktrees).
fn resolve_git_repo(cwd: &Path) -> Option<(PathBuf, PathBuf)> {
    let start = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    let mut dir = start.as_path();
    loop {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            let git_dir = dot_git.canonicalize().unwrap_or(dot_git);
            return Some((dir.to_path_buf(), git_dir));
        }
        if dot_git.is_file() {
            if let Some(git_dir) = parse_gitdir_file(&dot_git, dir) {
                return Some((dir.to_path_buf(), git_dir));
            }
        }
        dir = dir.parent()?;
    }
}

/// Reads a `.git` file (used by worktrees and submodules) containing `gitdir: <path>`.
fn parse_gitdir_file(dot_git: &Path, worktree_root: &Path) -> Option<PathBuf> {
    let contents = fs::read_to_string(dot_git).ok()?;
    let raw = contents
        .lines()
        .find_map(|line| line.strip_prefix("gitdir:"))?
        .trim();
    if raw.is_empty() {
        return None;
    }
    let path = Path::new(raw);
    let resolved = if path.is_absolute() {
        path.to_path_buf()
    } else {
        worktree_root.join(path)
    };
    Some(resolved.canonicalize().unwrap_or(resolved))
}

fn read_git_status(worktree_root: &Path) -> Option<GitStatus> {
    let mut cmd = Command::new("git");
    cmd.args([
        "--no-optional-locks",
        "status",
        "--porcelain=v2",
        "--branch",
    ])
    .env("GIT_OPTIONAL_LOCKS", "0")
    .current_dir(worktree_root);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Some(parse_porcelain_v2(&stdout))
}

/// Matches the branch and changed-file logic in `dispatch.zsh` and `dispatch.bash`.
fn parse_porcelain_v2(output: &str) -> GitStatus {
    let mut oid = "";
    let mut head = "";
    let mut changes = 0usize;
    for line in output.lines() {
        if let Some(rest) = line.strip_prefix("# branch.oid ") {
            oid = rest;
        } else if let Some(rest) = line.strip_prefix("# branch.head ") {
            head = rest;
        } else if line.starts_with('#') || line.is_empty() {
            continue;
        } else {
            changes += 1;
        }
    }
    let branch = if head == "(detached)" {
        if oid != "(initial)" {
            oid.chars().take(7).collect()
        } else {
            String::new()
        }
    } else {
        head.to_string()
    };
    GitStatus { branch, changes }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_normal_branch_and_changes() {
        let out = "\
# branch.oid 1234567890abcdef
# branch.head main
# branch.upstream origin/main
# branch.ab +1 -0
1 .M N... 100644 100644 100644 abc def src/main.rs
? untracked.txt
";
        assert_eq!(
            parse_porcelain_v2(out),
            GitStatus {
                branch: "main".into(),
                changes: 2,
            }
        );
    }

    #[test]
    fn parses_detached_head() {
        let out = "\
# branch.oid 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b
# branch.head (detached)
";
        assert_eq!(
            parse_porcelain_v2(out),
            GitStatus {
                branch: "9f86d08".into(),
                changes: 0,
            }
        );
    }

    #[test]
    fn parses_initial_detached_head() {
        let out = "\
# branch.oid (initial)
# branch.head (detached)
";
        assert_eq!(
            parse_porcelain_v2(out),
            GitStatus {
                branch: String::new(),
                changes: 0,
            }
        );
    }

    #[test]
    fn resolves_current_repo() {
        let cwd = std::env::current_dir().unwrap();
        let (root, git_dir) = resolve_git_repo(&cwd).expect("dispatch repo should resolve");
        assert!(root.join(".git").exists());
        assert!(git_dir.is_dir());
    }

    #[test]
    fn parses_worktree_gitdir_file() {
        let tmp = std::env::temp_dir().join(format!("dispatch-git-test-{}", std::process::id()));
        let worktree = tmp.join("wt");
        let real_git = tmp.join("main-git").join("worktrees").join("wt");
        fs::create_dir_all(&worktree).unwrap();
        fs::create_dir_all(&real_git).unwrap();
        fs::write(worktree.join(".git"), "gitdir: ../main-git/worktrees/wt\n").unwrap();

        let (root, git_dir) = resolve_git_repo(&worktree).expect("worktree should resolve");
        assert_eq!(root, worktree.canonicalize().unwrap());
        assert_eq!(git_dir, real_git.canonicalize().unwrap());

        let _ = fs::remove_dir_all(&tmp);
    }
}
