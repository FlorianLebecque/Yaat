//! Git through the `git` command (Stele: project/scroll/architecture/git-integration),
//! so the user's config, hooks, credentials and worktrees apply as in a
//! terminal. Every call blocks: the app runs them off the UI thread.

use std::{
    ops::Range,
    path::{Path, PathBuf},
    process::Command,
};

/// Folders not searched for nested repos: dependencies and build output.
const SKIPPED: &[&str] = &["node_modules", "target", "vendor"];

/// How deep below a project's folder nested repos are looked for.
// ponytail: a fixed depth, as VS Code's `git.repositoryScanMaxDepth`; a setting if a project nests deeper.
const SCAN_DEPTH: usize = 3;

/// `git` in `dir`, as every run here starts it.
fn command(dir: &Path) -> Command {
    let mut git = Command::new("git");
    // A repo's own config can name a program for fsmonitor, run by every
    // status: a folder that is merely opened must not run it. It only makes
    // status faster. Reading status must not take the index lock a
    // terminal's git wants either.
    git.args(["-c", "core.fsmonitor=false"]).current_dir(dir).env("GIT_OPTIONAL_LOCKS", "0");
    // No terminal to answer in: a credential prompt fails at once, with
    // git's message, instead of waiting unseen.
    git.env("GIT_TERMINAL_PROMPT", "0");
    // A path is a path: a file named `x*` or `:(glob)…` must not reach
    // other files through git's pattern syntax (discard deletes).
    git.env("GIT_LITERAL_PATHSPECS", "1");
    git
}

/// The output of a run that succeeded; else what git said, on either
/// stream (a merge reports its conflicts on its output).
fn finish(out: std::process::Output) -> Result<Vec<u8>, String> {
    if out.status.success() {
        return Ok(out.stdout);
    }
    let said = [&out.stderr, &out.stdout].map(|s| String::from_utf8_lossy(s).trim().to_string());
    Err(said.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n"))
}

/// Runs `git args` in `dir`; its output, or its error message.
pub fn run(dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    finish(command(dir).args(args).output().map_err(|e| format!("cannot run git: {e}"))?)
}

/// The repos a project at `root` shows: the one `root` is in, if any, then
/// those below it (side by side or nested), top-down. Hidden folders are not
/// searched, so a repo's own linked worktrees (`.claude/worktrees/…`) are not
/// listed as repos of their own.
pub fn repos(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(top) = run(root, &["rev-parse", "--show-toplevel"]) {
        out.push(PathBuf::from(String::from_utf8_lossy(&top).trim()));
    }
    find_below(root, SCAN_DEPTH, &mut out);
    out
}

fn find_below(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| e.file_name().to_str().is_some_and(|n| !n.starts_with('.') && !SKIPPED.contains(&n)))
        .map(|e| e.path())
        .collect();
    dirs.sort();
    for dir in dirs {
        // `.git` is a folder, or a file naming it (submodules, worktrees).
        if dir.join(".git").exists() {
            out.push(dir.clone());
        }
        if depth > 1 {
            find_below(&dir, depth - 1, out);
        }
    }
}

/// The repo's git folder (for a linked worktree, its own one under the main
/// repo's), where a commit, a staging or a checkout writes.
pub fn git_dir(repo: &Path) -> Option<PathBuf> {
    let out = run(repo, &["rev-parse", "--absolute-git-dir"]).ok()?;
    Some(PathBuf::from(String::from_utf8_lossy(&out).trim()))
}

/// The folders holding tracked files, `repo` itself first: where a change
/// to a file git knows happens.
pub fn tracked_dirs(repo: &Path) -> Vec<PathBuf> {
    let out = run(repo, &["ls-files", "-z"]).unwrap_or_default();
    let mut dirs = std::collections::BTreeSet::new();
    for file in String::from_utf8_lossy(&out).split('\0') {
        dirs.extend(Path::new(file).ancestors().skip(1).filter(|d| !d.as_os_str().is_empty()).map(|d| repo.join(d)));
    }
    std::iter::once(repo.to_path_buf()).chain(dirs).collect()
}

/// The branch checked out, and how it stands with its upstream.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Branch {
    /// None when detached.
    pub name: Option<String>,
    /// The commit checked out; None before the first commit.
    pub oid: Option<String>,
    pub upstream: Option<String>,
    /// Commits to push, and to pull.
    pub ahead: u32,
    pub behind: u32,
}

/// What happened to a file, on one side (staged, or in the working tree).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Untracked,
    Ignored,
    Conflicted,
}

/// One file `status` lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileStatus {
    /// From the repo's top folder.
    pub path: PathBuf,
    /// Its staged change, and its change in the working tree since.
    pub staged: Option<Change>,
    pub unstaged: Option<Change>,
    /// A rename's or copy's source.
    pub from: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub branch: Branch,
    pub files: Vec<FileStatus>,
}

/// The repo at `repo`'s branch and changed files, untracked files one by
/// one, ignored ones as their matching folder or file.
pub fn status(repo: &Path) -> Result<Status, String> {
    let out =
        run(repo, &["status", "--porcelain=v2", "-z", "--branch", "--untracked-files=all", "--ignored=matching"])?;
    Ok(parse_status(&String::from_utf8_lossy(&out)))
}

fn parse_status(out: &str) -> Status {
    let mut status = Status::default();
    let mut fields = out.split('\0');
    while let Some(entry) = fields.next() {
        let (kind, rest) = entry.split_once(' ').unwrap_or((entry, ""));
        let file = |path: &str, staged, unstaged, from: Option<&str>| FileStatus {
            path: PathBuf::from(path),
            staged,
            unstaged,
            from: from.map(PathBuf::from),
        };
        match kind {
            "#" => {
                let b = &mut status.branch;
                match rest.split_once(' ').unwrap_or((rest, "")) {
                    ("branch.oid", oid) => b.oid = (oid != "(initial)").then(|| oid.to_string()),
                    ("branch.head", head) => b.name = (head != "(detached)").then(|| head.to_string()),
                    ("branch.upstream", up) => b.upstream = Some(up.to_string()),
                    ("branch.ab", ab) => {
                        let mut n = ab.split(' ').map(|n| n[1..].parse().unwrap_or(0));
                        (b.ahead, b.behind) = (n.next().unwrap_or(0), n.next().unwrap_or(0));
                    }
                    _ => {}
                }
            }
            // `1 XY sub mH mI mW hH hI path`
            "1" => {
                let f: Vec<&str> = rest.splitn(8, ' ').collect();
                if let [xy, .., path] = f[..] {
                    let (x, y) = changes(xy);
                    status.files.push(file(path, x, y, None));
                }
            }
            // `2 XY sub mH mI mW hH hI Xscore path`, then the source alone.
            "2" => {
                let f: Vec<&str> = rest.splitn(9, ' ').collect();
                let from = fields.next();
                if let [xy, .., path] = f[..] {
                    let (x, y) = changes(xy);
                    status.files.push(file(path, x, y, from));
                }
            }
            // `u XY sub m1 m2 m3 mW h1 h2 h3 path`
            "u" => {
                if let Some(path) = rest.splitn(10, ' ').nth(9) {
                    status.files.push(file(path, None, Some(Change::Conflicted), None));
                }
            }
            "?" => status.files.push(file(rest, None, Some(Change::Untracked), None)),
            "!" => status.files.push(file(rest, None, Some(Change::Ignored), None)),
            _ => {}
        }
    }
    status
}

/// `XY`: the staged change, then the working tree's; `.` is none.
fn changes(xy: &str) -> (Option<Change>, Option<Change>) {
    let one = |c| match c {
        'M' => Some(Change::Modified),
        'A' => Some(Change::Added),
        'D' => Some(Change::Deleted),
        'R' => Some(Change::Renamed),
        'C' => Some(Change::Copied),
        'T' => Some(Change::TypeChanged),
        _ => None,
    };
    let mut c = xy.chars();
    (c.next().and_then(one), c.next().and_then(one))
}

/// `path` (from the repo's top folder) as HEAD stores it; None when HEAD has
/// no such file (new, untracked, no commit yet) or git cannot tell. Not
/// filtered as a checkout would be (`--filters`): that runs the smudge
/// programs a repo's own config names, so LFS files read as their pointer.
pub fn head_bytes(repo: &Path, path: &Path) -> Option<Vec<u8>> {
    blob(repo, "HEAD", path)
}

/// `path` as the index (what is staged) has it, read as [`head_bytes`] is.
pub fn index_bytes(repo: &Path, path: &Path) -> Option<Vec<u8>> {
    blob(repo, "", path)
}

/// `path` as `rev` has it (`""`: the index), read as [`head_bytes`] is.
pub fn blob(repo: &Path, rev: &str, path: &Path) -> Option<Vec<u8>> {
    let spec = format!("{rev}:{}", path.to_string_lossy().replace('\\', "/"));
    run(repo, &["cat-file", "blob", &spec]).ok()
}

/// HEAD's text with the line endings the working text uses, as `autocrlf`
/// or `eol=crlf` check it out, so only real changes differ.
pub fn as_checked_out(head: String, current: &str) -> String {
    if current.contains("\r\n") && !head.contains("\r\n") { head.replace('\n', "\r\n") } else { head }
}

/// A block of lines that differs between HEAD and the working text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    /// Byte ranges, then line ranges, in HEAD's text and the working one.
    pub head: Range<usize>,
    pub current: Range<usize>,
    pub head_lines: Range<usize>,
    pub current_lines: Range<usize>,
}

/// What changed from `head` to `current`, by lines, as agent review sees it.
pub fn hunks(head: &str, current: &str) -> Vec<Hunk> {
    crate::text::review::regions(head, current, false)
        .into_iter()
        .map(|(head, current, head_lines, current_lines)| Hunk { head, current, head_lines, current_lines })
        .collect()
}

/// Runs `git args` in `dir` with `input` on its standard input.
fn run_with_input(dir: &Path, args: &[&str], input: &[u8]) -> Result<Vec<u8>, String> {
    use std::{io::Write, process::Stdio};
    let mut child = command(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run git: {e}"))?;
    child.stdin.take().expect("piped").write_all(input).map_err(|e| e.to_string())?;
    finish(child.wait_with_output().map_err(|e| e.to_string())?)
}

/// Stages the lines `lines` of `current` (the working text of `path`, from
/// the repo's top folder): the hunks of the index's text against it that
/// touch them go into the index, nothing else. The index's text is changed
/// as text and stored as a blob, so no patch has to apply and no filter a
/// repo's config names runs; its line endings stay the index's.
pub fn stage_lines(repo: &Path, path: &Path, current: &str, lines: Range<usize>) -> Result<(), String> {
    rewrite_index(repo, path, current, |h| touches(&h.current_lines, &lines))
}

/// Unstages the lines `lines` of the index's text of `path`: the hunks of
/// it against HEAD that touch them go back to HEAD's lines.
pub fn unstage_lines(repo: &Path, path: &Path, lines: Range<usize>) -> Result<(), String> {
    let head = String::from_utf8_lossy(&head_bytes(repo, path).unwrap_or_default()).into_owned();
    rewrite_index(repo, path, &head, |h| touches(&h.head_lines, &lines))
}

/// Whether line range `r` touches `lines`, an empty range counting as the
/// line it sits at.
fn touches(r: &Range<usize>, lines: &Range<usize>) -> bool {
    r.start < lines.end.max(lines.start + 1) && lines.start < r.end.max(r.start + 1)
}

/// Moves the index's text of `path` toward `target`: the hunks between them
/// that `pick` keeps take `target`'s lines.
fn rewrite_index(repo: &Path, path: &Path, target: &str, pick: impl Fn(&Hunk) -> bool) -> Result<(), String> {
    let path = path.to_string_lossy().replace('\\', "/");
    let entry = String::from_utf8_lossy(&run(repo, &["ls-files", "-s", "--", &path])?).to_string();
    // `mode sha stage\tpath`
    let mode =
        entry.split(' ').next().filter(|m| !m.is_empty()).ok_or_else(|| format!("{path} is not in the index"))?;
    let stored = String::from_utf8(run(repo, &["cat-file", "blob", &format!(":{path}")])?)
        .map_err(|_| format!("{path} is not UTF-8 in the index"))?;
    let lf = !stored.contains("\r\n");
    let index = as_checked_out(stored, target);
    let mut text = index.clone();
    // From the end, so earlier byte ranges stay put.
    for h in hunks(&index, target).iter().rev().filter(|h| pick(h)) {
        text.replace_range(h.head.clone(), &target[h.current.clone()]);
    }
    if lf {
        text = text.replace("\r\n", "\n");
    }
    let sha = run_with_input(repo, &["hash-object", "-w", "--no-filters", "--stdin"], text.as_bytes())?;
    let sha = String::from_utf8_lossy(&sha).trim().to_string();
    run(repo, &["update-index", "--cacheinfo", &format!("{mode},{sha},{path}")])?;
    Ok(())
}

/// Stages a whole file (or every change, with `None`): new, changed or gone.
pub fn stage(repo: &Path, path: Option<&Path>) -> Result<(), String> {
    let path = path.map_or(".".into(), |p| p.to_string_lossy().replace('\\', "/"));
    run(repo, &["add", "-A", "--", &path]).map(drop)
}

/// Unstages a whole file (or everything, with `None`): the index takes
/// HEAD's version back; before the first commit, the file leaves it.
pub fn unstage(repo: &Path, path: Option<&Path>) -> Result<(), String> {
    let path = path.map_or(".".into(), |p| p.to_string_lossy().replace('\\', "/"));
    if run(repo, &["rev-parse", "--verify", "-q", "HEAD"]).is_ok() {
        run(repo, &["reset", "-q", "HEAD", "--", &path]).map(drop)
    } else {
        run(repo, &["rm", "-r", "-q", "--cached", "--", &path]).map(drop)
    }
}

/// Throws away the working tree's changes to `path` (from the repo's top
/// folder), or to every file with `None`: tracked files take the index's
/// text back (what is staged stays), untracked ones are deleted. Ignored
/// files and nested repos are left alone.
pub fn discard(repo: &Path, path: Option<&Path>) -> Result<(), String> {
    let Some(path) = path else {
        if !run(repo, &["ls-files"])?.is_empty() {
            run(repo, &["checkout", "-q", "--", "."])?;
        }
        return run(repo, &["clean", "-fdq", "--", "."]).map(drop);
    };
    let spec = path.to_string_lossy().replace('\\', "/");
    if run(repo, &["ls-files", "--error-unmatch", "--", &spec]).is_ok() {
        run(repo, &["checkout", "-q", "--", &spec]).map(drop)
    } else {
        run(repo, &["clean", "-fdq", "--", &spec]).map(drop)
    }
}

/// Whether anything is staged.
pub fn has_staged(repo: &Path) -> bool {
    // `--quiet` exits 1 when there is a difference.
    run(repo, &["diff", "--cached", "--quiet"]).is_err()
}

/// Commits what is staged with `message`, hooks and signing as the user's
/// config says. Nothing staged: every change goes in, new files too (a
/// smart commit). `amend`: replaces the last commit instead, keeping its
/// message when `message` is empty.
pub fn commit(repo: &Path, message: &str, amend: bool) -> Result<(), String> {
    let message = message.trim();
    if amend && message.is_empty() {
        return run(repo, &["commit", "--amend", "--no-edit"]).map(drop);
    }
    // A merge brings its own message.
    if message.is_empty() && state(repo) == Some(State::Merging) {
        return run(repo, &["commit", "--no-edit"]).map(drop);
    }
    if message.is_empty() {
        return Err("Write a commit message first.".into());
    }
    if !amend && !has_staged(repo) {
        stage(repo, None)?;
    }
    let args: &[&str] = if amend { &["commit", "--amend", "-F", "-"] } else { &["commit", "-F", "-"] };
    run_with_input(repo, args, message.as_bytes()).map(drop)
}

/// Undoes the last commit, keeping its changes staged; gives its message
/// back. The first commit is undone too, leaving no commit at all.
pub fn undo_commit(repo: &Path) -> Result<String, String> {
    let message = String::from_utf8_lossy(&run(repo, &["log", "-1", "--format=%B"])?).trim().to_string();
    if run(repo, &["rev-parse", "--verify", "-q", "HEAD~1"]).is_ok() {
        run(repo, &["reset", "--soft", "HEAD~1"])?;
    } else {
        run(repo, &["update-ref", "-d", "HEAD"])?;
    }
    Ok(message)
}

/// Pushes the branch to its upstream; a branch with none is published to
/// the first remote and tracks it from then on.
pub fn push(repo: &Path) -> Result<(), String> {
    if run(repo, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).is_ok() {
        return run(repo, &["push"]).map(drop);
    }
    let remotes = String::from_utf8_lossy(&run(repo, &["remote"])?).into_owned();
    let remote = remotes.lines().next().ok_or("This repository has no remote to push to.")?;
    run(repo, &["push", "-u", remote, "HEAD"]).map(drop)
}

/// Pulls the branch's upstream into it, as the user's config says (merge
/// or rebase).
pub fn pull(repo: &Path) -> Result<(), String> {
    run(repo, &["pull"]).map(drop)
}

/// Repo-local config keys a fetch nobody asked for accepts: what a clone,
/// a branch, user settings and line endings set. Any other key (an ssh
/// command, an askpass, a credential helper, `url.*.insteadOf`, includes,
/// submodules, protocols, hooks…) might start a program, so a repo that
/// sets one is not fetched by itself.
const UNASKED_FETCH_KEYS: &str = r"(?i)^(core\.(repositoryformatversion|filemode|bare|logallrefupdates|ignorecase|precomposeunicode|autocrlf|eol|symlinks|safecrlf|quotepath|longpaths)|remote\..+\.(url|pushurl|fetch|push|tagopt|prune|mirror|skipdefaultupdate)|branch\..+\.(remote|merge|rebase|pushremote|description)|user\.(name|email|signingkey)|pull\.(rebase|ff)|push\.(default|autosetupremote|followtags)|init\.defaultbranch|extensions\.(objectformat|worktreeconfig)|commit\.gpgsign|tag\.gpgsign|gpg\.format|fetch\.prune|color\..+)$";

/// A fetch nobody asked for (auto-fetch): as [`fetch`], but only for a
/// repo whose local config holds nothing but [`UNASKED_FETCH_KEYS`], with
/// hooks, submodules, auto gc and maintenance off.
pub fn fetch_unasked(repo: &Path) -> Result<(), String> {
    // Every key the repo itself sets: its config and, with
    // `extensions.worktreeConfig`, each working tree's own.
    let keys = run(repo, &["config", "--list", "--name-only", "--show-scope"])?;
    let allowed = regex::Regex::new(UNASKED_FETCH_KEYS).expect("a valid pattern");
    let other: Vec<String> = String::from_utf8_lossy(&keys)
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .filter(|(scope, k)| matches!(*scope, "local" | "worktree") && !allowed.is_match(k))
        .map(|(_, k)| k.to_string())
        .collect();
    if !other.is_empty() {
        return Err(format!("not fetched by itself: its config sets {}", other.join(", ")));
    }
    let off = [
        "core.hooksPath=/dev/null",
        "fetch.recurseSubmodules=false",
        "submodule.recurse=false",
        "gc.auto=0",
        "maintenance.auto=false",
    ];
    let mut args: Vec<&str> = off.iter().flat_map(|c| ["-c", c]).collect();
    args.extend(["fetch", "--all", "--prune"]);
    run(repo, &args).map(drop)
}

/// Fetches from every remote, pruning branches gone there.
pub fn fetch(repo: &Path) -> Result<(), String> {
    run(repo, &["fetch", "--all", "--prune"]).map(drop)
}

/// A branch, local or a remote's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchRef {
    /// `main`, or `origin/main` for a remote's.
    pub name: String,
    pub remote: bool,
    /// Checked out here.
    pub current: bool,
    /// Its last commit's time, seconds since the epoch.
    pub time: i64,
}

/// The repo's branches, local first, each most recent first; a remote's
/// branch that a local one tracks is left out (it is that branch).
pub fn branches(repo: &Path) -> Vec<BranchRef> {
    let out = run(
        repo,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname)%00%(HEAD)%00%(committerdate:unix)%00%(upstream:short)",
            "refs/heads",
            "refs/remotes",
        ],
    )
    .unwrap_or_default();
    let text = String::from_utf8_lossy(&out);
    let rows: Vec<Vec<&str>> = text.lines().map(|l| l.split('\0').collect()).collect();
    // A remote's branch a local one tracks is that branch: listed once, as the local one.
    let tracked: std::collections::HashSet<&str> = rows.iter().filter_map(|f| f.get(3).copied()).filter(|u| !u.is_empty()).collect();
    let mut all: Vec<BranchRef> = rows
        .iter()
        .filter_map(|f| {
            let (full, head, time) = (*f.first()?, *f.get(1)?, *f.get(2)?);
            let (name, remote) = match full.strip_prefix("refs/heads/") {
                Some(n) => (n, false),
                None => (full.strip_prefix("refs/remotes/")?, true),
            };
            // `origin/HEAD` only points at another branch.
            (!name.ends_with("/HEAD") && !(remote && tracked.contains(name))).then(|| BranchRef {
                name: name.to_string(),
                remote,
                current: head == "*",
                time: time.parse().unwrap_or(0),
            })
        })
        .collect();
    all.sort_by_key(|b| b.remote);
    all
}

/// Checks out branch `name`; a remote's (`origin/x`) becomes a local `x`
/// tracking it, or `x` itself when it exists.
pub fn switch(repo: &Path, name: &str, remote: bool) -> Result<(), String> {
    if remote {
        let local = name.split_once('/').map_or(name, |(_, b)| b);
        if run(repo, &["rev-parse", "--verify", "-q", &format!("refs/heads/{local}")]).is_ok() {
            return run(repo, &["switch", "-q", local]).map(drop);
        }
        return run(repo, &["switch", "-q", "--track", name]).map(drop);
    }
    run(repo, &["switch", "-q", name]).map(drop)
}

/// Makes branch `name` from `from` (HEAD when None) and checks it out.
pub fn create_branch(repo: &Path, name: &str, from: Option<&str>) -> Result<(), String> {
    let mut args = vec!["switch", "-q", "-c", name];
    args.extend(from);
    run(repo, &args).map(drop)
}

pub fn rename_branch(repo: &Path, old: &str, new: &str) -> Result<(), String> {
    run(repo, &["branch", "-m", old, new]).map(drop)
}

/// Deletes a local branch; one not merged anywhere is refused with git's
/// words unless `force`.
pub fn delete_branch(repo: &Path, name: &str, force: bool) -> Result<(), String> {
    run(repo, &["branch", if force { "-D" } else { "-d" }, name]).map(drop)
}

/// Merges `name` into the branch checked out; conflicts leave the repo
/// merging (see [`state`]).
pub fn merge(repo: &Path, name: &str) -> Result<(), String> {
    run(repo, &["merge", "--no-edit", name]).map(drop)
}

/// Rebases the branch checked out onto `name`; conflicts stop it midway.
pub fn rebase(repo: &Path, name: &str) -> Result<(), String> {
    run(repo, &["rebase", name]).map(drop)
}

/// What a repo is in the middle of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Merging,
    Rebasing,
    CherryPicking,
    Reverting,
}

/// Whether the repo at `repo` is midway through a merge, a rebase, a
/// cherry-pick or a revert.
pub fn state(repo: &Path) -> Option<State> {
    let dir = git_dir(repo)?;
    let has = |p: &str| dir.join(p).exists();
    if has("rebase-merge") || has("rebase-apply") {
        Some(State::Rebasing)
    } else if has("MERGE_HEAD") {
        Some(State::Merging)
    } else if has("CHERRY_PICK_HEAD") {
        Some(State::CherryPicking)
    } else if has("REVERT_HEAD") {
        Some(State::Reverting)
    } else {
        None
    }
}

/// Gives up the merge, rebase, cherry-pick or revert under way.
pub fn abort(repo: &Path, state: State) -> Result<(), String> {
    let what = match state {
        State::Merging => "merge",
        State::Rebasing => "rebase",
        State::CherryPicking => "cherry-pick",
        State::Reverting => "revert",
    };
    run(repo, &[what, "--abort"]).map(drop)
}

/// Goes on with the rebase (or cherry-pick, revert) once conflicts are
/// staged, keeping each commit's message; a merge is finished by
/// committing.
pub fn continue_(repo: &Path, state: State) -> Result<(), String> {
    let what = match state {
        State::Rebasing => "rebase",
        State::CherryPicking => "cherry-pick",
        State::Reverting => "revert",
        State::Merging => return run(repo, &["commit", "--no-edit"]).map(drop),
    };
    run(repo, &["-c", "core.editor=true", what, "--continue"]).map(drop)
}

/// A stash entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stash {
    /// `stash@{n}`.
    pub name: String,
    pub sha: String,
    pub message: String,
    pub time: i64,
}

/// The repo's stashes, newest first.
pub fn stashes(repo: &Path) -> Vec<Stash> {
    let out = run(repo, &["stash", "list", "--format=%gd%x00%H%x00%gs%x00%ct"]).unwrap_or_default();
    String::from_utf8_lossy(&out)
        .lines()
        .filter_map(|l| {
            let mut f = l.split('\0');
            Some(Stash {
                name: f.next()?.to_string(),
                sha: f.next()?.to_string(),
                message: f.next()?.to_string(),
                time: f.next()?.parse().unwrap_or(0),
            })
        })
        .collect()
}

/// Puts every change away, new files too, under `message` (git's own when
/// empty), leaving the working tree as HEAD.
pub fn stash(repo: &Path, message: &str) -> Result<(), String> {
    // git's stash of untracked files leaves them behind under literal
    // pathspecs (git 2.43); no path is passed here anyway.
    let mut args = vec!["--no-literal-pathspecs", "stash", "push", "--include-untracked"];
    if !message.trim().is_empty() {
        args.extend(["-m", message.trim()]);
    }
    run(repo, &args).map(drop)
}

/// What to do with a stash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StashOp {
    /// Its changes back, the stash kept.
    Apply,
    /// Its changes back, the stash dropped (kept if they conflict).
    Pop,
    Drop,
}

pub fn stash_op(repo: &Path, name: &str, op: StashOp) -> Result<(), String> {
    let verb = match op {
        StashOp::Apply => "apply",
        StashOp::Pop => "pop",
        StashOp::Drop => "drop",
    };
    run(repo, &["stash", verb, "-q", name]).map(drop)
}

/// The files `sha` changed against its first parent (a stash: against
/// where it was made), with how; a commit with no parent: all its files.
pub fn commit_files(repo: &Path, sha: &str) -> Vec<(Change, PathBuf)> {
    let parent = format!("{sha}^1");
    let out = if run(repo, &["rev-parse", "--verify", "-q", &parent]).is_ok() {
        run(repo, &["diff", "--name-status", "-z", "--no-renames", &parent, sha])
    } else {
        run(repo, &["diff-tree", "--root", "-r", "--name-status", "-z", "--no-renames", "--no-commit-id", sha])
    };
    let out = String::from_utf8_lossy(&out.unwrap_or_default()).into_owned();
    let mut f = out.split('\0').filter(|s| !s.is_empty());
    let mut files = Vec::new();
    while let (Some(how), Some(path)) = (f.next(), f.next()) {
        let change = match how.chars().next() {
            Some('A') => Change::Added,
            Some('D') => Change::Deleted,
            Some('T') => Change::TypeChanged,
            _ => Change::Modified,
        };
        files.push((change, PathBuf::from(path)));
    }
    files
}

/// A working tree of the repo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    /// The branch checked out there; None when detached.
    pub branch: Option<String>,
    /// The repo's own folder, not a linked one.
    pub main: bool,
}

/// The repo's working trees, its own first.
pub fn worktrees(repo: &Path) -> Vec<Worktree> {
    let out = run(repo, &["worktree", "list", "--porcelain"]).unwrap_or_default();
    let mut all: Vec<Worktree> = Vec::new();
    for line in String::from_utf8_lossy(&out).lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            all.push(Worktree { path: PathBuf::from(path), branch: None, main: all.is_empty() });
        } else if let (Some(w), Some(b)) = (all.last_mut(), line.strip_prefix("branch refs/heads/")) {
            w.branch = Some(b.to_string());
        }
    }
    all
}

/// Where a new working tree for `branch` goes: beside the repo, named
/// `<repo>-<branch>` (slashes as dashes).
pub fn worktree_path(repo: &Path, branch: &str) -> PathBuf {
    let name = repo.file_name().map_or_else(|| "repo".into(), |n| n.to_string_lossy().into_owned());
    repo.with_file_name(format!("{name}-{}", branch.replace('/', "-")))
}

/// Makes a working tree at `path` on a new branch `branch` from HEAD.
pub fn add_worktree(repo: &Path, path: &Path, branch: &str) -> Result<(), String> {
    run(repo, &["worktree", "add", "-q", "-b", branch, &path.to_string_lossy()]).map(drop)
}

/// Removes a linked working tree; one with changes is refused with git's
/// words.
pub fn remove_worktree(repo: &Path, path: &Path) -> Result<(), String> {
    run(repo, &["worktree", "remove", &path.to_string_lossy()]).map(drop)
}

/// Pulls the branch's upstream into it, then pushes it there, as the
/// user's config says (merge or rebase, hooks, credentials). The first
/// error stops it.
pub fn sync(repo: &Path) -> Result<(), String> {
    run(repo, &["pull"])?;
    run(repo, &["push"])?;
    Ok(())
}

/// A commit as blame names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub sha: String,
    pub author: String,
    /// Seconds since the epoch.
    pub time: i64,
    pub summary: String,
}

/// Who last changed each line of a file at HEAD.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Blame {
    pub commits: Vec<Commit>,
    /// Per line of `head`, an index into `commits`.
    pub lines: Vec<usize>,
    /// The file at HEAD, to follow the working text's lines.
    pub head: String,
}

/// Blames `path` (from the repo's top folder) as HEAD has it. The working
/// file is not read: git would run the repo's clean filters on it; changes
/// since HEAD are found by [`Blame::map`] instead.
pub fn blame(repo: &Path, path: &Path) -> Result<Blame, String> {
    let path = path.to_string_lossy().replace('\\', "/");
    let out = run(repo, &["blame", "--porcelain", "--no-textconv", "HEAD", "--", &path])?;
    let head = String::from_utf8_lossy(&head_bytes(repo, Path::new(&path)).unwrap_or_default()).into_owned();
    let mut blame = parse_blame(&String::from_utf8_lossy(&out));
    blame.head = head;
    Ok(blame)
}

fn parse_blame(out: &str) -> Blame {
    let mut b = Blame::default();
    let mut by_sha: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut current = 0;
    for line in out.lines() {
        if line.starts_with('\t') {
            // The line's text closes its entry.
            b.lines.push(current);
            continue;
        }
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        if key.len() == 40 && key.bytes().all(|c| c.is_ascii_hexdigit()) {
            current = *by_sha.entry(key.to_string()).or_insert_with(|| {
                b.commits.push(Commit { sha: key.to_string(), author: String::new(), time: 0, summary: String::new() });
                b.commits.len() - 1
            });
            continue;
        }
        let c = &mut b.commits[current];
        match key {
            "author" => c.author = value.to_string(),
            "author-time" => c.time = value.parse().unwrap_or(0),
            "summary" => c.summary = value.to_string(),
            _ => {}
        }
    }
    b
}

impl Blame {
    /// The commit of each line of `current` (the working text), as an index
    /// into `commits`; None for a line changed since HEAD.
    pub fn map(&self, current: &str) -> Vec<Option<usize>> {
        let head = as_checked_out(self.head.clone(), current);
        let count = current.split('\n').count();
        let mut out = Vec::with_capacity(count);
        let mut head_line = 0;
        for h in hunks(&head, current) {
            while out.len() < h.current_lines.start {
                out.push(self.lines.get(head_line).copied());
                head_line += 1;
            }
            out.extend(h.current_lines.map(|_| None));
            head_line = h.head_lines.end;
        }
        while out.len() < count {
            out.push(self.lines.get(head_line).copied());
            head_line += 1;
        }
        out
    }
}

/// How long ago `then` was, from `now` (seconds since the epoch), as people
/// say it: "just now", "5 minutes ago", "3 days ago", "2 years ago".
pub fn ago(then: i64, now: i64) -> String {
    let s = (now - then).max(0);
    let (n, unit) = match s {
        0..60 => return "just now".into(),
        60..3600 => (s / 60, "minute"),
        3600..86400 => (s / 3600, "hour"),
        86400..2592000 => (s / 86400, "day"),
        2592000..31536000 => (s / 2592000, "month"),
        _ => (s / 31536000, "year"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

/// One row of a diff, by 0-based line in the old text and the new.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffRow {
    Same { old: usize, new: usize },
    Removed { old: usize },
    Added { new: usize },
}

/// `old` against `new`, line by line, whitespace counted: unchanged lines
/// once, then within each change the lines removed before those added.
pub fn diff_rows(old: &str, new: &str) -> Vec<DiffRow> {
    use similar::DiffOp::*;
    let mut rows = Vec::new();
    for op in similar::TextDiff::from_lines(old, new).ops() {
        match *op {
            Equal { old_index, new_index, len } => {
                rows.extend((0..len).map(|i| DiffRow::Same { old: old_index + i, new: new_index + i }))
            }
            Delete { old_index, old_len, .. } => {
                rows.extend((old_index..old_index + old_len).map(|old| DiffRow::Removed { old }))
            }
            Insert { new_index, new_len, .. } => {
                rows.extend((new_index..new_index + new_len).map(|new| DiffRow::Added { new }))
            }
            Replace { old_index, old_len, new_index, new_len } => {
                rows.extend((old_index..old_index + old_len).map(|old| DiffRow::Removed { old }));
                rows.extend((new_index..new_index + new_len).map(|new| DiffRow::Added { new }));
            }
        }
    }
    rows
}

/// A row side by side: the old line left, the new right, either missing
/// where the other side has more lines; `changed` in a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SplitRow {
    pub old: Option<usize>,
    pub new: Option<usize>,
    pub changed: bool,
}

/// The rows side by side: in a change, removed and added lines pair up in
/// order, the shorter side padded.
pub fn split_rows(rows: &[DiffRow]) -> Vec<SplitRow> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        if let DiffRow::Same { old, new } = rows[i] {
            out.push(SplitRow { old: Some(old), new: Some(new), changed: false });
            i += 1;
            continue;
        }
        let removed: Vec<usize> =
            rows[i..].iter().map_while(|r| if let DiffRow::Removed { old } = r { Some(*old) } else { None }).collect();
        i += removed.len();
        let added: Vec<usize> =
            rows[i..].iter().map_while(|r| if let DiffRow::Added { new } = r { Some(*new) } else { None }).collect();
        i += added.len();
        for k in 0..removed.len().max(added.len()) {
            out.push(SplitRow { old: removed.get(k).copied(), new: added.get(k).copied(), changed: true });
        }
    }
    out
}

/// A conflict a merge left in a file, by 0-based line: `<<<<<<<` at
/// `start`, `|||||||` (the base, in diff3 style) at `base`, `=======` at
/// `mid`, `>>>>>>>` at `end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub start: usize,
    pub base: Option<usize>,
    pub mid: usize,
    pub end: usize,
}

impl Conflict {
    /// Our side's lines (the branch checked out), and theirs.
    pub fn current(&self) -> Range<usize> {
        self.start + 1..self.base.unwrap_or(self.mid)
    }

    pub fn incoming(&self) -> Range<usize> {
        self.mid + 1..self.end
    }
}

/// The conflicts in `text`; a block left unclosed is not one.
pub fn conflicts(text: &str) -> Vec<Conflict> {
    let mut out = Vec::new();
    let mut open: Option<Conflict> = None;
    for (i, line) in text.split('\n').enumerate() {
        let marker =
            |m: &str| line.starts_with(m) && (line.len() == 7 || line.as_bytes()[7] == b' ' || line.ends_with('\r'));
        match &mut open {
            None if marker("<<<<<<<") => open = Some(Conflict { start: i, base: None, mid: 0, end: 0 }),
            Some(c) if c.mid == 0 && c.base.is_none() && marker("|||||||") => c.base = Some(i),
            Some(c) if c.mid == 0 && marker("=======") => c.mid = i,
            Some(c) if c.mid != 0 && marker(">>>>>>>") => {
                c.end = i;
                out.extend(open.take());
            }
            _ => {}
        }
    }
    out
}

/// Which side of a conflict to keep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Take {
    Current,
    Incoming,
    Both,
}

/// The bytes of `text` a conflict takes (its markers included) and what
/// to put there instead.
pub fn resolve(text: &str, c: &Conflict, take: Take) -> (Range<usize>, String) {
    let starts: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect();
    let at = |l: usize| starts.get(l).copied().unwrap_or(text.len());
    let lines = |r: Range<usize>| text[at(r.start)..at(r.end)].to_string();
    let kept = match take {
        Take::Current => lines(c.current()),
        Take::Incoming => lines(c.incoming()),
        Take::Both => lines(c.current()) + &lines(c.incoming()),
    };
    (at(c.start)..at(c.end + 1), kept)
}

/// The commits that changed `path` (from the repo's top folder), newest
/// first, through renames, each with the file's path then.
pub fn file_history(repo: &Path, path: &Path) -> Vec<(Commit, PathBuf)> {
    let spec = path.to_string_lossy().replace('\\', "/");
    let out = run(repo, &["log", "--follow", "--name-only", "--format=%x1e%H%x00%an%x00%at%x00%s", "--", &spec])
        .unwrap_or_default();
    String::from_utf8_lossy(&out)
        .split('\x1e')
        .filter_map(|record| {
            let mut lines = record.lines();
            let mut f = lines.next()?.split('\0');
            let commit = Commit {
                sha: f.next()?.to_string(),
                author: f.next()?.to_string(),
                time: f.next()?.parse().unwrap_or(0),
                summary: f.next().unwrap_or("").to_string(),
            };
            let at = lines.find(|l| !l.is_empty()).map_or_else(|| path.to_path_buf(), PathBuf::from);
            Some((commit, at))
        })
        .collect()
}

/// A commit of the graph: who, when, what, its parents and the refs on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphCommit {
    pub commit: Commit,
    pub parents: Vec<String>,
    /// `HEAD -> main`, `origin/main`, `tag: v1`.
    pub refs: Vec<String>,
}

/// The newest `limit` commits of every branch, children before parents.
pub fn graph_commits(repo: &Path, limit: usize) -> Vec<GraphCommit> {
    let n = format!("-n{limit}");
    let out = run(repo, &["log", "--all", "--topo-order", &n, "--format=%H%x00%P%x00%D%x00%an%x00%at%x00%s"])
        .unwrap_or_default();
    String::from_utf8_lossy(&out)
        .lines()
        .filter_map(|l| {
            let mut f = l.split('\0');
            let (sha, parents, refs) = (f.next()?, f.next()?, f.next()?);
            Some(GraphCommit {
                commit: Commit {
                    sha: sha.to_string(),
                    author: f.next()?.to_string(),
                    time: f.next()?.parse().unwrap_or(0),
                    summary: f.next().unwrap_or("").to_string(),
                },
                parents: parents.split(' ').filter(|p| !p.is_empty()).map(str::to_string).collect(),
                refs: refs.split(", ").filter(|r| !r.is_empty()).map(str::to_string).collect(),
            })
        })
        .collect()
}

/// How one row of the graph is drawn, by lane (0 leftmost).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GraphRow {
    /// The commit's lane.
    pub lane: usize,
    /// Lanes passing by without a commit here.
    pub through: Vec<usize>,
    /// Lanes coming down into the commit (its children's).
    pub from_above: Vec<usize>,
    /// Lanes leaving the commit downward, one per parent.
    pub to_below: Vec<usize>,
    /// How many lanes the row spans.
    pub width: usize,
}

/// Lays `commits` (children first) out in lanes: a commit takes the lane
/// a child left for it (the leftmost, if several), else the first free one;
/// its first parent continues its lane, other parents take free ones.
pub fn graph_rows(commits: &[GraphCommit]) -> Vec<GraphRow> {
    let mut lanes: Vec<Option<&str>> = Vec::new();
    let mut rows = Vec::with_capacity(commits.len());
    for c in commits {
        let sha = c.commit.sha.as_str();
        let from_above: Vec<usize> = (0..lanes.len()).filter(|&l| lanes[l] == Some(sha)).collect();
        let through: Vec<usize> = (0..lanes.len()).filter(|&l| lanes[l].is_some_and(|s| s != sha)).collect();
        let free = |lanes: &Vec<Option<&str>>| lanes.iter().position(Option::is_none).unwrap_or(lanes.len());
        let lane = from_above.first().copied().unwrap_or_else(|| free(&lanes));
        for &l in &from_above {
            lanes[l] = None;
        }
        let mut to_below = Vec::new();
        for (i, p) in c.parents.iter().enumerate() {
            // A parent another child already waits for: join its lane.
            if let Some(k) = lanes.iter().position(|s| *s == Some(p.as_str())) {
                to_below.push(k);
                continue;
            }
            let k = if i == 0 { lane } else { free(&lanes) };
            if k == lanes.len() {
                lanes.push(None);
            }
            lanes[k] = Some(p.as_str());
            to_below.push(k);
        }
        while lanes.last() == Some(&None) {
            lanes.pop();
        }
        let width = [lane + 1, lanes.len()].into_iter().chain(from_above.iter().map(|l| l + 1)).max().unwrap_or(1);
        rows.push(GraphRow { lane, through, from_above, to_below, width });
    }
    rows
}

/// The commits to push (on HEAD, not its upstream) and to pull (the other
/// way); both empty without an upstream.
pub fn outgoing_incoming(repo: &Path) -> (std::collections::HashSet<String>, std::collections::HashSet<String>) {
    let list = |range: &str| -> std::collections::HashSet<String> {
        let out = run(repo, &["rev-list", range]).unwrap_or_default();
        String::from_utf8_lossy(&out).lines().map(str::to_string).collect()
    };
    (list("@{u}..HEAD"), list("HEAD..@{u}"))
}

/// A line's mark in the gutter, against HEAD.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Added,
    Changed,
    /// Lines were removed just above this one; `DeletedBelow`, below (the end).
    DeletedAbove,
    DeletedBelow,
}

/// Each marked line of `current` (0-based), from its [`hunks`] against a
/// base. Lines in `skip` (an agent's changes still in review) get none:
/// review shows them.
pub fn marks(hunks: &[Hunk], current: &str, skip: &[Range<usize>]) -> std::collections::BTreeMap<usize, Mark> {
    let mut out = std::collections::BTreeMap::new();
    let skipped = |l: usize| skip.iter().any(|r| r.contains(&l));
    let last = current.split('\n').count().saturating_sub(1);
    for h in hunks {
        if h.current_lines.is_empty() {
            let at = h.current_lines.start;
            let (line, mark) = if at > last || (at == last && current.ends_with('\n')) {
                (last.saturating_sub(current.ends_with('\n') as usize), Mark::DeletedBelow)
            } else {
                (at, Mark::DeletedAbove)
            };
            if !skipped(at) {
                out.entry(line).or_insert(mark);
            }
            continue;
        }
        let mark = if h.head_lines.is_empty() { Mark::Added } else { Mark::Changed };
        out.extend(h.current_lines.clone().filter(|&l| !skipped(l)).map(|l| (l, mark)));
    }
    out
}

#[cfg(test)]
mod tests;
