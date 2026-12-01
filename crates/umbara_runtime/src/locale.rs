//! The player's language, as the system has it, for `App.language`.

/// A language tag like "es-ES" or "en-US"; "en" if the system doesn't say.
pub fn system_language() -> String {
    from_env()
        .or_else(from_system)
        .unwrap_or_else(|| "en".to_owned())
}

/// "es_ES.UTF-8" (or "es_ES@euro") as "es-ES"; nothing for "C" and "POSIX".
pub fn tag_of(locale: &str) -> Option<String> {
    let base = locale.split(['.', '@']).next()?.trim();
    if base.is_empty() || base == "C" || base == "POSIX" {
        return None;
    }
    Some(base.replace('_', "-"))
}

fn from_env() -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .find_map(|v| tag_of(&v))
}

#[cfg(windows)]
fn from_system() -> Option<String> {
    use std::os::windows::process::CommandExt;
    // Without a console window flashing up.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new("reg")
        .args([
            "query",
            r"HKCU\Control Panel\International",
            "/v",
            "LocaleName",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .find(|l| l.contains("LocaleName"))
        .and_then(|l| l.split_whitespace().last())
        .and_then(tag_of)
}

#[cfg(target_os = "macos")]
fn from_system() -> Option<String> {
    let out = std::process::Command::new("defaults")
        .args(["read", "-g", "AppleLocale"])
        .output()
        .ok()?;
    tag_of(String::from_utf8_lossy(&out.stdout).trim())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn from_system() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locales_become_language_tags() {
        assert_eq!(tag_of("es_ES.UTF-8").as_deref(), Some("es-ES"));
        assert_eq!(tag_of("de_DE@euro").as_deref(), Some("de-DE"));
        assert_eq!(tag_of("en-US").as_deref(), Some("en-US"));
        assert_eq!(tag_of("C"), None);
        assert_eq!(tag_of("POSIX.UTF-8"), None);
        assert!(!system_language().is_empty());
    }
}
