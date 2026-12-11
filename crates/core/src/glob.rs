//! Globs as anchored regexes: `**` any folders, `*` within a name, `?` one
//! character. Used for folders the projects scan skips and file type
//! associations.

/// An anchored regex for `glob`.
pub fn to_regex(glob: &str) -> String {
    let chars: Vec<char> = glob.chars().collect();
    let mut re = String::from("^");
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '*' && chars.get(i + 1) == Some(&'*') {
            let at_segment_start = i == 0 || chars[i - 1] == '/';
            if at_segment_start && chars.get(i + 2) == Some(&'/') {
                // `**/`: no folders or any.
                re.push_str("(?:.*/)?");
                i += 3;
                continue;
            } else if i > 0 && chars[i - 1] == '/' && i + 2 == chars.len() {
                // A trailing `/**`: the folder itself or anything in it.
                re.pop();
                re.push_str("(?:/.*)?");
            } else {
                re.push_str(".*");
            }
            i += 2;
            continue;
        }
        match c {
            '*' => re.push_str("[^/]*"),
            '?' => re.push_str("[^/]"),
            c => re.push_str(&regex::escape(&c.to_string())),
        }
        i += 1;
    }
    re.push('$');
    re
}
