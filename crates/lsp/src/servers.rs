//! Which language server runs for a language, by Yaat's language id
//! (`yaat_core::text::syntax::Language::id`), and the id LSP knows it by.

/// A server to start: its command line, and the LSP `languageId` of the
/// language it was picked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    pub command: Vec<String>,
    pub language_id: &'static str,
}

impl Server {
    /// What tells servers apart: languages served by the same program (C and
    /// C++, TypeScript and JavaScript) share one process.
    pub fn key(&self) -> &str {
        &self.command[0]
    }
}

/// The server for `language`: from `overrides` (`"php: phpactor language-server"`
/// lines), else the usual one for it. None when there is none.
pub fn for_language(language: &str, overrides: &[String]) -> Option<Server> {
    let language_id = language_id(language)?;
    let custom = overrides.iter().find_map(|line| {
        let (lang, command) = line.split_once(':')?;
        (lang.trim() == language).then(|| command.split_whitespace().map(str::to_string).collect::<Vec<_>>())
    });
    let command = match custom {
        Some(c) if !c.is_empty() => c,
        _ => default_command(language)?.iter().map(|s| s.to_string()).collect(),
    };
    Some(Server { command, language_id })
}

fn default_command(language: &str) -> Option<&'static [&'static str]> {
    Some(match language {
        "rust" => &["rust-analyzer"],
        "php" => &["intelephense", "--stdio"],
        "csharp" => &["csharp-ls"],
        "c" | "cpp" => &["clangd"],
        "go" => &["gopls"],
        "python" => &["pyright-langserver", "--stdio"],
        "typescript" | "tsx" | "javascript" => &["typescript-language-server", "--stdio"],
        "yaml" => &["yaml-language-server", "--stdio"],
        "bash" => &["bash-language-server", "start"],
        "cmake" => &["cmake-language-server"],
        _ => return None,
    })
}

fn language_id(language: &str) -> Option<&'static str> {
    Some(match language {
        "rust" => "rust",
        "php" => "php",
        "csharp" => "csharp",
        "c" => "c",
        "cpp" => "cpp",
        "go" => "go",
        "python" => "python",
        "typescript" => "typescript",
        "tsx" => "typescriptreact",
        "javascript" => "javascript",
        "yaml" => "yaml",
        "bash" => "shellscript",
        "cmake" => "cmake",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_overrides_and_shared_servers() {
        let php = for_language("php", &[]).unwrap();
        assert_eq!(php.command, ["intelephense", "--stdio"]);
        let custom = for_language("php", &["php: phpactor language-server".into()]).unwrap();
        assert_eq!(custom.command, ["phpactor", "language-server"]);
        assert_eq!(custom.language_id, "php");
        assert_eq!(for_language("c", &[]).unwrap().key(), for_language("cpp", &[]).unwrap().key());
        assert_eq!(for_language("tsx", &[]).unwrap().language_id, "typescriptreact");
        assert!(for_language("toml", &[]).is_none());
    }
}
