//! Issue trackers ("forges": Gitea, GitHub, GitLab, …) behind one trait, so
//! a new one is a type and one registration. Each runs its own command line
//! tool (`gt` or `tea`, `gh`, `glab`), which holds the sign-in, as `git.rs` runs `git`.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use serde_json::Value;

/// A forge: knows which hosts it serves and reads their issues.
pub trait Forge: Send + Sync {
    /// Its name, shown to people: "Gitea".
    fn name(&self) -> &'static str;
    /// Whether it serves repos on `host` (`github.com`, `git.example.org`).
    fn serves(&self, host: &str) -> bool;
    /// Issue (or pull request) `number` of `remote`, with its comments.
    /// Blocking: run it off the UI thread. `repo` is the local clone.
    fn issue(&self, repo: &Path, remote: &Remote, number: u64) -> Result<Issue, String>;
}

/// Where a repo lives on its forge, read from its remote's URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    pub host: String,
    /// `owner/name`, or `group/sub/name` on GitLab.
    pub path: String,
}

impl Remote {
    /// `https://host/o/r.git`, `ssh://git@host:22/o/r.git`, `git@host:o/r.git`.
    pub fn parse(url: &str) -> Option<Remote> {
        let url = url.trim();
        let (host, path) = match url.split_once("://") {
            Some((_, rest)) => rest.split_once('/')?,
            None => url.split_once(':')?,
        };
        let host = host.rsplit('@').next()?.split(':').next()?.to_string();
        let path = path.trim_matches('/').trim_end_matches(".git").to_string();
        (!host.is_empty() && path.contains('/')).then_some(Remote { host, path })
    }

    /// The remote `origin` of the repo at `repo`, else its first one.
    pub fn of_repo(repo: &Path) -> Option<Remote> {
        let remotes = crate::vcs::git::run(repo, &["remote"]).ok()?;
        let remotes = String::from_utf8_lossy(&remotes).into_owned();
        let name = remotes
            .lines()
            .find(|r| *r == "origin")
            .or(remotes.lines().next())?;
        Remote::parse(&String::from_utf8_lossy(
            &crate::vcs::git::run(repo, &["remote", "get-url", name]).ok()?,
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub state: State,
    pub pull: bool,
    pub author: String,
    pub labels: Vec<Label>,
    /// Markdown.
    pub body: String,
    /// Its page on the forge.
    pub url: String,
    /// Seconds since the epoch.
    pub created: Option<i64>,
    pub comments: Vec<Comment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum State {
    #[default]
    Open,
    Closed,
    Merged,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    pub name: String,
    /// `0xRRGGBB`, when the forge gives one.
    pub color: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Comment {
    pub author: String,
    /// Markdown.
    pub body: String,
    pub created: Option<i64>,
}

pub struct Gitea;

impl Forge for Gitea {
    fn name(&self) -> &'static str {
        "Gitea"
    }

    /// The hosts `gt` or `tea` is signed in to.
    fn serves(&self, host: &str) -> bool {
        gitea_cli(host).is_some()
    }

    fn issue(&self, repo: &Path, remote: &Remote, number: u64) -> Result<Issue, String> {
        let tool = gitea_cli(&remote.host).unwrap_or("gt");
        let at = format!("repos/{}/issues/{number}", remote.path);
        let issue = cli(repo, tool, &["api", &at])?;
        let comments = cli(repo, tool, &["api", &format!("{at}/comments")])?;
        Ok(github_shaped(&issue, &comments))
    }
}

/// The Gitea command line tool signed in to `host`: `gt` (gitea-cli), or
/// `tea`, which it replaces.
fn gitea_cli(host: &str) -> Option<&'static str> {
    if config_names("gitea-cli/hosts.yml", host) {
        Some("gt")
    } else if config_names("tea/config.yml", host) {
        Some("tea")
    } else {
        None
    }
}

pub struct GitHub;

impl Forge for GitHub {
    fn name(&self) -> &'static str {
        "GitHub"
    }

    fn serves(&self, host: &str) -> bool {
        host == "github.com" || config_names("gh/hosts.yml", host)
    }

    fn issue(&self, repo: &Path, remote: &Remote, number: u64) -> Result<Issue, String> {
        let at = format!("repos/{}/issues/{number}", remote.path);
        let host = ["--hostname", &remote.host];
        let issue = cli(repo, "gh", &[&["api", &at][..], &host].concat())?;
        let comments = cli(
            repo,
            "gh",
            &[&["api", &format!("{at}/comments")][..], &host].concat(),
        )?;
        Ok(github_shaped(&issue, &comments))
    }
}

pub struct GitLab;

impl Forge for GitLab {
    fn name(&self) -> &'static str {
        "GitLab"
    }

    fn serves(&self, host: &str) -> bool {
        host == "gitlab.com" || config_names("glab-cli/config.yml", host)
    }

    fn issue(&self, repo: &Path, remote: &Remote, number: u64) -> Result<Issue, String> {
        let at = format!(
            "projects/{}/issues/{number}",
            remote.path.replace('/', "%2F")
        );
        let host = ["--hostname", &remote.host];
        let i = cli(repo, "glab", &[&["api", &at][..], &host].concat())?;
        let notes = cli(
            repo,
            "glab",
            &[
                &["api", &format!("{at}/notes?sort=asc&per_page=100")][..],
                &host,
            ]
            .concat(),
        )?;
        Ok(Issue {
            number,
            title: text(&i["title"]),
            state: if i["state"] == "closed" {
                State::Closed
            } else {
                State::Open
            },
            pull: false,
            author: text(&i["author"]["username"]),
            labels: list(&i["labels"])
                .iter()
                .map(|l| Label {
                    name: text(l),
                    color: None,
                })
                .collect(),
            body: text(&i["description"]),
            url: text(&i["web_url"]),
            created: epoch(&text(&i["created_at"])),
            comments: list(&notes)
                .iter()
                // "changed the description", "added label": not comments.
                .filter(|n| n["system"] != true)
                .map(|n| Comment {
                    author: text(&n["author"]["username"]),
                    body: text(&n["body"]),
                    created: epoch(&text(&n["created_at"])),
                })
                .collect(),
        })
    }
}

/// An issue as GitHub's REST API gives it, which Gitea's copies.
fn github_shaped(i: &Value, comments: &Value) -> Issue {
    let pull = &i["pull_request"];
    let merged = pull["merged"] == true || pull["merged_at"].is_string();
    Issue {
        number: i["number"].as_u64().unwrap_or_default(),
        title: text(&i["title"]),
        state: match text(&i["state"]).as_str() {
            _ if merged => State::Merged,
            "closed" => State::Closed,
            _ => State::Open,
        },
        pull: pull.is_object(),
        author: text(&i["user"]["login"]),
        labels: list(&i["labels"])
            .iter()
            .map(|l| Label {
                name: text(&l["name"]),
                color: u32::from_str_radix(text(&l["color"]).trim_start_matches('#'), 16).ok(),
            })
            .collect(),
        body: text(&i["body"]),
        url: text(&i["html_url"]),
        created: epoch(&text(&i["created_at"])),
        comments: list(comments)
            .iter()
            .map(|c| Comment {
                author: text(&c["user"]["login"]),
                body: text(&c["body"]),
                created: epoch(&text(&c["created_at"])),
            })
            .collect(),
    }
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

/// Runs `program args` in `dir` and reads its output as JSON.
fn cli(dir: &Path, program: &str, args: &[&str]) -> Result<Value, String> {
    let out = Command::new(program)
        .args(args)
        .current_dir(dir)
        .output()
        .map_err(|e| format!("cannot run {program}: {e}"))?;
    // An API error is JSON with a message, and `tea` exits 0 on it.
    match serde_json::from_slice::<Value>(&out.stdout) {
        Ok(v) if v.is_object() && v["message"].is_string() => Err(text(&v["message"])),
        Ok(v) if out.status.success() => Ok(v),
        _ => Err(
            Some(String::from_utf8_lossy(&out.stderr).trim().to_string())
                .filter(|e| !e.is_empty())
                .unwrap_or_else(|| format!("{program} failed")),
        ),
    }
}

/// Whether the tool's config file (under `~/.config`) names `host`.
fn config_names(file: &str, host: &str) -> bool {
    let dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    dir.and_then(|d| std::fs::read_to_string(d.join(file)).ok())
        .is_some_and(|c| {
            c.lines()
                .any(|l| l.contains(&format!("//{host}")) || l.trim().trim_end_matches(':') == host)
        })
}

/// Seconds since the epoch of an RFC 3339 time (`2026-12-05T10:11:12+01:00`,
/// `…Z`, fractions of a second ignored).
pub fn epoch(s: &str) -> Option<i64> {
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d, hh, mm, ss) = (
        n(0..4)?,
        n(5..7)?,
        n(8..10)?,
        n(11..13)?,
        n(14..16)?,
        n(17..19)?,
    );
    let zone = s[19..].trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match zone.as_bytes().first() {
        Some(b'+' | b'-') => {
            let h: i64 = zone.get(1..3)?.parse().ok()?;
            let m: i64 = zone.get(4..6)?.parse().ok()?;
            if zone.starts_with('-') {
                -(h * 3600 + m * 60)
            } else {
                h * 3600 + m * 60
            }
        }
        _ => 0,
    };
    // Days from civil (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468;
    Some(days * 86400 + hh * 3600 + mm * 60 + ss - offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_remotes() {
        let r = |host: &str, path: &str| {
            Some(Remote {
                host: host.into(),
                path: path.into(),
            })
        };
        assert_eq!(
            Remote::parse("https://git.formfl.be/florian/Yaat.git"),
            r("git.formfl.be", "florian/Yaat")
        );
        assert_eq!(
            Remote::parse("git@github.com:o/r.git\n"),
            r("github.com", "o/r")
        );
        assert_eq!(
            Remote::parse("ssh://git@gitlab.com:22/g/sub/r"),
            r("gitlab.com", "g/sub/r")
        );
        assert_eq!(Remote::parse("/local/path"), None);
    }

    #[test]
    fn reads_times() {
        assert_eq!(epoch("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(epoch("2026-12-05T10:00:00+01:00"), Some(1796461200));
        assert_eq!(epoch("2026-12-05T09:00:00.123Z"), Some(1796461200));
    }

    #[test]
    fn reads_a_github_shaped_issue() {
        let i = serde_json::json!({"number": 7, "title": "T", "state": "closed", "user": {"login": "a"},
            "labels": [{"name": "bug", "color": "e11d21"}], "body": "b", "html_url": "u",
            "pull_request": {"merged": true}, "created_at": "1970-01-01T00:00:00Z"});
        let c = serde_json::json!([{"user": {"login": "b"}, "body": "hi", "created_at": "1970-01-01T00:01:00Z"}]);
        let issue = github_shaped(&i, &c);
        assert_eq!(
            (issue.state, issue.pull, issue.labels[0].color),
            (State::Merged, true, Some(0xe11d21))
        );
        assert_eq!(
            (issue.comments[0].author.as_str(), issue.comments[0].created),
            ("b", Some(60))
        );
    }
}
