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
