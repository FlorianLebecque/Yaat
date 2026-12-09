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
mod tests {
    use super::*;

    /// A scratch folder, emptied; git there ignores the user's own config.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("yaat-git-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = try_git(dir, args);
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    fn try_git(dir: &Path, args: &[&str]) -> std::process::Output {
        Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap()
    }

    fn write(dir: &Path, path: &str, text: &str) {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn get<'a>(s: &'a Status, path: &str) -> &'a FileStatus {
        s.files.iter().find(|f| f.path == Path::new(path)).unwrap_or_else(|| panic!("{path} not in {:?}", s.files))
    }

    #[test]
    fn status_reads_branch_and_every_kind_of_change() {
        let dir = scratch("status");
        git(&dir, &["init", "-q", "-b", "main"]);
        assert_eq!(status(&dir).unwrap().branch, Branch { name: Some("main".into()), ..Branch::default() });

        write(&dir, ".gitignore", "build/\n");
        write(&dir, "kept.txt", "a\n");
        write(&dir, "gone.txt", "a\n");
        write(&dir, "old name.txt", "same\n");
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "one"]);

        write(&dir, "kept.txt", "b\n");
        git(&dir, &["add", "kept.txt"]);
        write(&dir, "kept.txt", "c\n");
        std::fs::remove_file(dir.join("gone.txt")).unwrap();
        git(&dir, &["mv", "old name.txt", "new name.txt"]);
        write(&dir, "new/deep.txt", "x\n");
        write(&dir, "build/out.o", "x\n");

        let s = status(&dir).unwrap();
        assert!(s.branch.oid.is_some());
        assert_eq!(tracked_dirs(&dir), std::slice::from_ref(&dir));
        assert_eq!(git_dir(&dir).unwrap().canonicalize().unwrap(), dir.join(".git").canonicalize().unwrap());
        assert_eq!(get(&s, "kept.txt").staged, Some(Change::Modified));
        assert_eq!(get(&s, "kept.txt").unstaged, Some(Change::Modified));
        assert_eq!(get(&s, "gone.txt").unstaged, Some(Change::Deleted));
        let renamed = get(&s, "new name.txt");
        assert_eq!((renamed.staged, renamed.from.as_deref()), (Some(Change::Renamed), Some(Path::new("old name.txt"))));
        // Untracked files one by one; an ignored folder as itself.
        assert_eq!(get(&s, "new/deep.txt").unstaged, Some(Change::Untracked));
        assert_eq!(get(&s, "build/").unstaged, Some(Change::Ignored));
        assert_eq!(s.files.len(), 5);

        git(&dir, &["add", "new/deep.txt"]);
        assert_eq!(tracked_dirs(&dir), [dir.clone(), dir.join("new")]);
    }

    #[test]
    fn status_reads_ahead_behind_and_conflicts() {
        let dir = scratch("ab");
        let (up, here) = (dir.join("up"), dir.join("here"));
        std::fs::create_dir_all(&up).unwrap();
        git(&up, &["init", "-q", "-b", "main"]);
        write(&up, "f.txt", "base\n");
        git(&up, &["add", "."]);
        git(&up, &["commit", "-qm", "base"]);
        git(&dir, &["clone", "-q", "up", "here"]);

        write(&up, "f.txt", "theirs\n");
        git(&up, &["commit", "-qam", "theirs"]);
        write(&here, "f.txt", "ours\n");
        git(&here, &["commit", "-qam", "ours"]);
        git(&here, &["fetch", "-q"]);
        let b = status(&here).unwrap().branch;
        assert_eq!((b.upstream.as_deref(), b.ahead, b.behind), (Some("origin/main"), 1, 1));

        // A merge that conflicts leaves the file conflicted.
        assert!(!try_git(&here, &["merge", "-q", "origin/main"]).status.success());
        assert_eq!(get(&status(&here).unwrap(), "f.txt").unstaged, Some(Change::Conflicted));
    }

    #[test]
    fn head_text_is_filtered_and_diffed_by_lines() {
        let dir = scratch("head");
        git(&dir, &["init", "-q"]);
        // Stored with LF, checked out with CRLF: HEAD reads as checked out.
        git(&dir, &["config", "core.autocrlf", "true"]);
        let working = "a\r\nb\r\nc\r\n";
        write(&dir, "f.txt", working);
        assert_eq!(head_bytes(&dir, Path::new("f.txt")), None);
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "one"]);
        let stored = String::from_utf8(head_bytes(&dir, Path::new("f.txt")).unwrap()).unwrap();
        assert_eq!(stored, "a\nb\nc\n");
        let head = as_checked_out(stored, working);
        assert_eq!(head, working);
        assert_eq!(as_checked_out("a\n".into(), "a\n"), "a\n");

        // b changed, d added after c.
        let h = hunks(&head, "a\r\nB\r\nc\r\nd\r\n");
        assert_eq!(
            h.iter().map(|h| (h.head_lines.clone(), h.current_lines.clone())).collect::<Vec<_>>(),
            [(1..2, 1..2), (3..3, 3..4)]
        );
        assert_eq!(&head[h[0].head.clone()], "b\r\n");
        assert!(hunks(&head, &head).is_empty());
        assert_eq!(head_bytes(&dir, Path::new("missing.txt")), None);
    }

    #[test]
    fn marks_say_added_changed_and_where_lines_went() {
        use Mark::*;
        let head = "a\nb\nc\nd\n";
        let m = |current: &str, skip: &[Range<usize>]| {
            marks(&hunks(head, current), current, skip).into_iter().collect::<Vec<_>>()
        };
        assert_eq!(m(head, &[]), []);
        // b changed, d replaced by x; a line added; lines removed.
        assert_eq!(m("a\nB\nc\nx\n", &[]), [(1, Changed), (3, Changed)]);
        assert_eq!(m("a\nb\nnew\nc\nd\n", &[]), [(2, Added)]);
        assert_eq!(m("b\nc\nd\n", &[]), [(0, DeletedAbove)]);
        assert_eq!(m("a\nd\n", &[]), [(1, DeletedAbove)]);
        // The last lines gone: marked below the new last line.
        assert_eq!(m("a\nb\n", &[]), [(1, DeletedBelow)]);
        // An agent's change in review shows no git mark.
        assert_eq!(m("a\nb\nnew\nc\nd\n", std::slice::from_ref(&(2..3))), []);
    }

    #[test]
    fn one_hunk_is_staged_and_the_others_are_not() {
        let dir = scratch("stage");
        git(&dir, &["init", "-q"]);
        write(&dir, "f.txt", "a\nb\nc\nd\ne\n");
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "one"]);
        // b changed, a line added after d.
        let working = "a\nB\nc\nd\nnew\ne\n";
        write(&dir, "f.txt", working);
        stage_lines(&dir, Path::new("f.txt"), working, 4..5).unwrap();
        let index = |d: &Path| String::from_utf8(index_bytes(d, Path::new("f.txt")).unwrap()).unwrap();
        assert_eq!(index(&dir), "a\nb\nc\nd\nnew\ne\n");
        // The other one, from a line in it; then nothing is left to stage.
        stage_lines(&dir, Path::new("f.txt"), working, 1..2).unwrap();
        assert_eq!(index(&dir), working);
        let f = get(&status(&dir).unwrap(), "f.txt").clone();
        assert_eq!((f.staged, f.unstaged), (Some(Change::Modified), None));

        // A removal, staged from the line where it was; CRLF working text
        // over an LF index keeps the index LF.
        git(&dir, &["config", "core.autocrlf", "true"]);
        let working = "a\r\nB\r\nc\r\nnew\r\ne\r\n";
        write(&dir, "f.txt", working);
        stage_lines(&dir, Path::new("f.txt"), working, 3..3).unwrap();
        assert_eq!(index(&dir), "a\nB\nc\nnew\ne\n");
        assert!(stage_lines(&dir, Path::new("absent.txt"), "", 0..1).is_err());
    }

    #[test]
    fn sync_pulls_then_pushes_and_stops_at_a_conflict() {
        let dir = scratch("sync");
        git(&dir, &["init", "-q", "--bare", "-b", "main", "up.git"]);
        git(&dir, &["clone", "-q", "up.git", "a"]);
        let (a, b) = (dir.join("a"), dir.join("b"));
        write(&a, "f.txt", "base\n");
        git(&a, &["add", "."]);
        git(&a, &["commit", "-qm", "base"]);
        git(&a, &["push", "-q", "-u", "origin", "main"]);
        git(&dir, &["clone", "-q", "up.git", "b"]);
        for (k, v) in [("pull.rebase", "false"), ("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false")]
        {
            git(&b, &["config", k, v]);
        }

        // Theirs and ours touch different files: both end up on both sides.
        write(&a, "f.txt", "theirs\n");
        git(&a, &["commit", "-qam", "theirs"]);
        git(&a, &["push", "-q"]);
        write(&b, "g.txt", "ours\n");
        git(&b, &["add", "."]);
        git(&b, &["commit", "-qm", "ours"]);
        sync(&b).unwrap();
        assert_eq!(std::fs::read_to_string(b.join("f.txt")).unwrap(), "theirs\n");
        let s = status(&b).unwrap().branch;
        assert_eq!((s.ahead, s.behind), (0, 0));

        // The same lines changed on both sides: git's message, the file conflicted.
        git(&a, &["pull", "-q"]);
        write(&a, "f.txt", "x\n");
        git(&a, &["commit", "-qam", "x"]);
        git(&a, &["push", "-q"]);
        write(&b, "f.txt", "y\n");
        git(&b, &["commit", "-qam", "y"]);
        let err = sync(&b).unwrap_err();
        assert!(err.to_lowercase().contains("conflict"), "{err}");
        assert_eq!(get(&status(&b).unwrap(), "f.txt").unstaged, Some(Change::Conflicted));
    }

    #[test]
    fn blame_names_each_line_and_follows_the_working_text() {
        let dir = scratch("blame");
        git(&dir, &["init", "-q"]);
        write(&dir, "f.txt", "a\nb\nc\n");
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "first"]);
        write(&dir, "f.txt", "a\nB\nc\n");
        git(&dir, &["commit", "-qam", "second one"]);
        let b = blame(&dir, Path::new("f.txt")).unwrap();
        let summaries = |current: &str| -> Vec<Option<String>> {
            b.map(current).into_iter().map(|c| c.map(|i| b.commits[i].summary.clone())).collect()
        };
        let (first, second) = (Some("first".to_string()), Some("second one".to_string()));
        assert_eq!(summaries("a\nB\nc\n"), [first.clone(), second.clone(), first.clone(), None]);
        assert_eq!(b.commits[b.lines[1]].author, "t");
        assert!(b.commits[0].time > 0);
        // A line added above: the others keep their commits; the new one has none.
        assert_eq!(summaries("new\na\nB\nc\n"), [None, first.clone(), second, first, None]);
        assert!(blame(&dir, Path::new("absent.txt")).is_err());
        assert_eq!(ago(100, 100), "just now");
        assert_eq!(ago(0, 3 * 86400), "3 days ago");
        assert_eq!(ago(0, 3600), "1 hour ago");
    }

    #[test]
    fn diffs_lay_out_inline_and_side_by_side() {
        use DiffRow::*;
        // b changed, trailing space on c counted, e added.
        let rows = diff_rows("a\nb\nc\nd\n", "a\nB\nc \nd\ne\n");
        assert_eq!(
            rows,
            [
                Same { old: 0, new: 0 },
                Removed { old: 1 },
                Removed { old: 2 },
                Added { new: 1 },
                Added { new: 2 },
                Same { old: 3, new: 3 },
                Added { new: 4 }
            ]
        );
        let pairs =
            |rows: &[DiffRow]| split_rows(rows).into_iter().map(|r| (r.old, r.new, r.changed)).collect::<Vec<_>>();
        assert_eq!(
            pairs(&rows),
            [
                (Some(0), Some(0), false),
                (Some(1), Some(1), true),
                (Some(2), Some(2), true),
                (Some(3), Some(3), false),
                (None, Some(4), true)
            ]
        );
        assert_eq!(
            pairs(&diff_rows("a\nb\nc\n", "a\n")),
            [(Some(0), Some(0), false), (Some(1), None, true), (Some(2), None, true)]
        );
    }

    #[test]
    fn files_and_hunks_are_staged_and_unstaged() {
        let dir = scratch("unstage");
        git(&dir, &["init", "-q"]);
        write(&dir, "f.txt", "a\nb\nc\nd\n");
        // Before the first commit, unstaging takes a file out of the index.
        stage(&dir, Some(Path::new("f.txt"))).unwrap();
        assert_eq!(get(&status(&dir).unwrap(), "f.txt").staged, Some(Change::Added));
        unstage(&dir, None).unwrap();
        assert_eq!(get(&status(&dir).unwrap(), "f.txt").unstaged, Some(Change::Untracked));
        stage(&dir, None).unwrap();
        git(&dir, &["commit", "-qm", "one"]);

        // Both hunks staged, then the second one (index line 3) unstaged.
        let working = "a\nB\nc\nD\n";
        write(&dir, "f.txt", working);
        stage(&dir, Some(Path::new("f.txt"))).unwrap();
        unstage_lines(&dir, Path::new("f.txt"), 3..4).unwrap();
        let index = String::from_utf8(index_bytes(&dir, Path::new("f.txt")).unwrap()).unwrap();
        assert_eq!(index, "a\nB\nc\nd\n");
        unstage(&dir, Some(Path::new("f.txt"))).unwrap();
        let f = get(&status(&dir).unwrap(), "f.txt").clone();
        assert_eq!((f.staged, f.unstaged), (None, Some(Change::Modified)));
    }

    #[test]
    fn discarding_restores_tracked_files_and_deletes_new_ones() {
        let dir = scratch("discard");
        git(&dir, &["init", "-q"]);
        write(&dir, "f.txt", "a\n");
        write(&dir, "g.txt", "a\n");
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "one"]);
        // Staged stays staged; the change after it goes.
        write(&dir, "f.txt", "b\n");
        stage(&dir, Some(Path::new("f.txt"))).unwrap();
        write(&dir, "f.txt", "c\n");
        write(&dir, "new/n.txt", "n\n");
        discard(&dir, Some(Path::new("f.txt"))).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("f.txt")).unwrap(), "b\n");
        discard(&dir, Some(Path::new("new/n.txt"))).unwrap();
        assert!(!dir.join("new/n.txt").exists());
        // A name that reads as a pattern deletes only itself.
        write(&dir, "x*", "1\n");
        write(&dir, "xy", "2\n");
        discard(&dir, Some(Path::new("x*"))).unwrap();
        assert!(!dir.join("x*").exists() && dir.join("xy").exists());
        std::fs::remove_file(dir.join("xy")).unwrap();
        write(&dir, "g.txt", "z\n");
        write(&dir, "other.txt", "o\n");
        discard(&dir, None).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("g.txt")).unwrap(), "a\n");
        assert!(!dir.join("other.txt").exists());
        assert_eq!(std::fs::read_to_string(dir.join("f.txt")).unwrap(), "b\n");
    }

    #[test]
    fn commits_are_made_amended_undone_and_pushed() {
        let dir = scratch("commit");
        git(&dir, &["init", "-q", "--bare", "-b", "main", "up.git"]);
        git(&dir, &["clone", "-q", "up.git", "r"]);
        let r = dir.join("r");
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false")] {
            git(&r, &["config", k, v]);
        }
        let last = |r: &Path| String::from_utf8(run(r, &["log", "-1", "--format=%s"]).unwrap()).unwrap();
        write(&r, "a.txt", "a\n");
        assert!(commit(&r, "  ", false).is_err());
        // Nothing staged: everything goes in, the new file too.
        commit(&r, "first", false).unwrap();
        assert_eq!(last(&r).trim(), "first");
        assert!(status(&r).unwrap().files.is_empty());
        write(&r, "a.txt", "b\n");
        stage(&r, None).unwrap();
        commit(&r, "", true).unwrap();
        assert_eq!(last(&r).trim(), "first");
        commit(&r, "first, amended", true).unwrap();
        assert_eq!(last(&r).trim(), "first, amended");
        // No upstream yet: published, then tracked.
        push(&r).unwrap();
        assert_eq!(status(&r).unwrap().branch.upstream.as_deref(), Some("origin/main"));
        write(&r, "b.txt", "b\n");
        commit(&r, "second\n\nwith a body", false).unwrap();
        assert_eq!(undo_commit(&r).unwrap(), "second\n\nwith a body");
        assert_eq!(get(&status(&r).unwrap(), "b.txt").staged, Some(Change::Added));
        fetch(&r).unwrap();
        fetch_unasked(&r).unwrap();
        // A repo whose config names a program is not fetched unasked.
        git(&r, &["config", "core.sshCommand", "touch pwned; ssh"]);
        assert!(fetch_unasked(&r).unwrap_err().contains("core.sshcommand"));
        git(&r, &["config", "--unset", "core.sshCommand"]);
        // Not on the list, so refused too: what a denylist would miss.
        for (k, v) in [("core.askPass", "touch pwned"), ("url.ext::x.insteadOf", "/up")] {
            git(&r, &["config", k, v]);
            assert!(fetch_unasked(&r).is_err(), "{k}");
            git(&r, &["config", "--unset", k]);
        }
        // A working tree's own config file counts as the repo's.
        git(&r, &["config", "extensions.worktreeConfig", "true"]);
        git(&r, &["config", "--worktree", "core.sshCommand", "touch pwned; ssh"]);
        assert!(fetch_unasked(&r).unwrap_err().contains("core.sshcommand"));
        git(&r, &["config", "--worktree", "--unset", "core.sshCommand"]);
        fetch_unasked(&r).unwrap();
        // The first commit undone leaves none.
        let solo = scratch("commit-solo");
        git(&solo, &["init", "-q"]);
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false")] {
            git(&solo, &["config", k, v]);
        }
        write(&solo, "x.txt", "x\n");
        commit(&solo, "only", false).unwrap();
        assert_eq!(undo_commit(&solo).unwrap(), "only");
        assert_eq!(status(&solo).unwrap().branch.oid, None);
    }

    #[test]
    fn branches_are_listed_switched_made_renamed_merged_and_deleted() {
        let dir = scratch("branches");
        git(&dir, &["init", "-q", "--bare", "-b", "main", "up.git"]);
        git(&dir, &["clone", "-q", "up.git", "r"]);
        let r = dir.join("r");
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false")] {
            git(&r, &["config", k, v]);
        }
        write(&r, "f.txt", "a\n");
        commit(&r, "base", false).unwrap();
        push(&r).unwrap();
        create_branch(&r, "topic", None).unwrap();
        write(&r, "f.txt", "topic\n");
        commit(&r, "on topic", false).unwrap();
        git(&r, &["push", "-q", "origin", "topic"]);
        let names = |r: &Path| branches(r).into_iter().map(|b| (b.name, b.remote, b.current)).collect::<Vec<_>>();
        let all = names(&r);
        assert!(all.contains(&("topic".into(), false, true)) && all.contains(&("origin/topic".into(), true, false)));
        assert_eq!(all.iter().position(|b| b.1), Some(2), "local first: {all:?}");
        // `main` tracks `origin/main`: one branch, listed once; `topic` was pushed without tracking.
        assert!(!all.iter().any(|b| b.0 == "origin/main"), "tracked remote hidden: {all:?}");

        switch(&r, "main", false).unwrap();
        rename_branch(&r, "topic", "feature").unwrap();
        // A remote's branch with its local one gone comes back tracking it.
        switch(&r, "origin/topic", true).unwrap();
        assert_eq!(status(&r).unwrap().branch.upstream.as_deref(), Some("origin/topic"));
        switch(&r, "main", false).unwrap();
        // Not merged: refused; merged, then deleted.
        assert!(delete_branch(&r, "feature", false).is_err());
        merge(&r, "feature").unwrap();
        delete_branch(&r, "feature", false).unwrap();

        // A conflicting merge leaves the repo merging, until aborted.
        create_branch(&r, "other", Some("HEAD~1")).unwrap();
        write(&r, "f.txt", "other\n");
        commit(&r, "on other", false).unwrap();
        switch(&r, "main", false).unwrap();
        assert!(merge(&r, "other").is_err());
        assert_eq!(state(&r), Some(State::Merging));
        abort(&r, State::Merging).unwrap();
        assert_eq!(state(&r), None);
        // Resolved and finished with an empty message: the merge's own.
        assert!(merge(&r, "other").is_err());
        write(&r, "f.txt", "both\n");
        stage(&r, None).unwrap();
        commit(&r, "", false).unwrap();
        assert_eq!(state(&r), None);
        // A rebase that conflicts stops midway.
        create_branch(&r, "side", Some("HEAD~2")).unwrap();
        write(&r, "f.txt", "side\n");
        commit(&r, "on side", false).unwrap();
        assert!(rebase(&r, "main").is_err());
        assert_eq!(state(&r), Some(State::Rebasing));
        write(&r, "f.txt", "resolved\n");
        stage(&r, None).unwrap();
        continue_(&r, State::Rebasing).unwrap();
        assert_eq!(state(&r), None);
    }

    #[test]
    fn stashes_are_made_listed_applied_popped_and_dropped() {
        let dir = scratch("stash");
        git(&dir, &["init", "-q"]);
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false")] {
            git(&dir, &["config", k, v]);
        }
        write(&dir, "f.txt", "a\n");
        commit(&dir, "base", false).unwrap();
        assert_eq!(commit_files(&dir, "HEAD"), [(Change::Added, PathBuf::from("f.txt"))]);
        write(&dir, "f.txt", "b\n");
        write(&dir, "new.txt", "n\n");
        stash(&dir, "work in progress").unwrap();
        assert!(status(&dir).unwrap().files.is_empty());
        let list = stashes(&dir);
        assert_eq!((list.len(), list[0].name.as_str()), (1, "stash@{0}"));
        assert!(list[0].message.ends_with("work in progress"), "{}", list[0].message);
        assert_eq!(commit_files(&dir, &list[0].sha), [(Change::Modified, PathBuf::from("f.txt"))]);
        stash_op(&dir, "stash@{0}", StashOp::Apply).unwrap();
        assert_eq!(stashes(&dir).len(), 1);
        assert_eq!(std::fs::read_to_string(dir.join("new.txt")).unwrap(), "n\n");
        discard(&dir, None).unwrap();
        stash_op(&dir, "stash@{0}", StashOp::Pop).unwrap();
        assert!(stashes(&dir).is_empty());
        stash(&dir, "").unwrap();
        stash_op(&dir, "stash@{0}", StashOp::Drop).unwrap();
        assert!(stashes(&dir).is_empty() && status(&dir).unwrap().files.is_empty());
    }

    #[test]
    fn worktrees_are_listed_added_and_removed() {
        let dir = scratch("worktrees");
        let r = dir.join("proj");
        std::fs::create_dir_all(&r).unwrap();
        git(&r, &["init", "-q", "-b", "main"]);
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false")] {
            git(&r, &["config", k, v]);
        }
        write(&r, "f.txt", "a\n");
        commit(&r, "base", false).unwrap();
        let at = worktree_path(&r, "feat/x");
        assert_eq!(at, dir.join("proj-feat-x"));
        add_worktree(&r, &at, "feat/x").unwrap();
        let all = worktrees(&r);
        assert_eq!(all.len(), 2);
        assert!(all[0].main && all[0].branch.as_deref() == Some("main"));
        assert_eq!((all[1].branch.as_deref(), all[1].main), (Some("feat/x"), false));
        // Changes there: refused; clean: gone.
        write(&at, "f.txt", "changed\n");
        assert!(remove_worktree(&r, &at).is_err());
        discard(&at, None).unwrap();
        remove_worktree(&r, &at).unwrap();
        assert_eq!(worktrees(&r).len(), 1);
    }

    #[test]
    fn conflicts_are_found_and_resolved() {
        let text = "a\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> topic\nb\n<<<<<<< HEAD\nx\n||||||| base\no\n=======\ny\n>>>>>>> t\n";
        let all = conflicts(text);
        assert_eq!(
            all,
            [Conflict { start: 1, base: None, mid: 3, end: 5 }, Conflict { start: 7, base: Some(9), mid: 11, end: 13 }]
        );
        let apply = |c: &Conflict, take| {
            let (r, kept) = resolve(text, c, take);
            format!("{}{kept}{}", &text[..r.start], &text[r.end..])
        };
        assert!(apply(&all[0], Take::Current).starts_with("a\nours\nb\n"));
        assert!(apply(&all[0], Take::Incoming).starts_with("a\ntheirs\nb\n"));
        assert!(apply(&all[0], Take::Both).starts_with("a\nours\ntheirs\nb\n"));
        assert!(apply(&all[1], Take::Current).ends_with("b\nx\n"));
        // An unclosed block, or a marker inside a line, is not a conflict.
        assert!(conflicts("<<<<<<< HEAD\nx\n=======\n").is_empty());
        assert!(conflicts("a <<<<<<< b\n").is_empty());
    }

    #[test]
    fn a_files_history_follows_renames() {
        let dir = scratch("history");
        git(&dir, &["init", "-q"]);
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false")] {
            git(&dir, &["config", k, v]);
        }
        write(&dir, "old.txt", "one\ntwo\nthree\nfour\n");
        commit(&dir, "made", false).unwrap();
        write(&dir, "other.txt", "x\n");
        commit(&dir, "elsewhere", false).unwrap();
        git(&dir, &["mv", "old.txt", "new.txt"]);
        commit(&dir, "renamed", false).unwrap();
        write(&dir, "new.txt", "one\ntwo\nthree\nfive\n");
        commit(&dir, "edited", false).unwrap();
        let h = file_history(&dir, Path::new("new.txt"));
        let got: Vec<(&str, &str)> = h.iter().map(|(c, p)| (c.summary.as_str(), p.to_str().unwrap())).collect();
        assert_eq!(got, [("edited", "new.txt"), ("renamed", "new.txt"), ("made", "old.txt")]);
        assert_eq!(h[0].0.author, "t");
    }

    #[test]
    fn graph_lanes_fork_and_merge() {
        let c = |sha: &str, parents: &[&str]| GraphCommit {
            commit: Commit { sha: sha.into(), author: String::new(), time: 0, summary: String::new() },
            parents: parents.iter().map(|p| p.to_string()).collect(),
            refs: Vec::new(),
        };
        // m merges b into a; a and b both come from r.
        let commits = [c("m", &["a", "b"]), c("b", &["r"]), c("a", &["r"]), c("r", &[])];
        let rows = graph_rows(&commits);
        let r = |row: &GraphRow| (row.lane, row.through.clone(), row.from_above.clone(), row.to_below.clone());
        assert_eq!(r(&rows[0]), (0, vec![], vec![], vec![0, 1]));
        assert_eq!(r(&rows[1]), (1, vec![0], vec![1], vec![1]));
        // a's parent r is already awaited in lane 1: a joins it.
        assert_eq!(r(&rows[2]), (0, vec![1], vec![0], vec![1]));
        assert_eq!(r(&rows[3]), (1, vec![], vec![1], vec![]));
        assert_eq!(rows.iter().map(|r| r.width).max(), Some(2));

        let dir = scratch("graph");
        git(&dir, &["init", "-q", "-b", "main"]);
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false")] {
            git(&dir, &["config", k, v]);
        }
        write(&dir, "f.txt", "a\n");
        commit(&dir, "one", false).unwrap();
        write(&dir, "f.txt", "b\n");
        commit(&dir, "two", false).unwrap();
        let g = graph_commits(&dir, 10);
        assert_eq!(g.iter().map(|c| c.commit.summary.as_str()).collect::<Vec<_>>(), ["two", "one"]);
        assert_eq!(g[0].refs, ["HEAD -> main"]);
        assert_eq!(g[0].parents, [g[1].commit.sha.clone()]);
        assert_eq!(outgoing_incoming(&dir), Default::default());
    }

    #[test]
    fn repos_are_found_inside_and_below() {
        let dir = scratch("repos");
        for r in ["a", "b/inner", "node_modules/dep", ".hidden/wt"] {
            std::fs::create_dir_all(dir.join(r)).unwrap();
            git(&dir.join(r), &["init", "-q"]);
        }
        let found: Vec<PathBuf> =
            repos(&dir).into_iter().map(|r| r.strip_prefix(&dir).unwrap().to_path_buf()).collect();
        assert_eq!(found, [PathBuf::from("a"), PathBuf::from("b/inner")]);
        // From inside a repo: that repo first.
        let inside = repos(&dir.join("a"));
        assert_eq!(inside.first().map(|p| p.canonicalize().unwrap()), Some(dir.join("a").canonicalize().unwrap()));
    }
}
