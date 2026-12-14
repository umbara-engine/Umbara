//! Version control: scenes and prefabs merged by Git through the editor (`umbara merge`), and
//! a project set up for it (`.gitattributes`, the merge driver in the repository's config).

use std::path::Path;
use std::process::Command;

/// What a project's `.gitattributes` says: scenes and prefabs go through Umbara's merge, and
/// every text asset keeps LF line ends whatever system checks it out.
pub const GITATTRIBUTES: &str = "\
# Scenes and prefabs are merged entity by entity (Assets > Set Up Git Merging).
*.uscene merge=umbara
*.uprefab merge=umbara
# Text assets keep LF line ends on every system.
*.uscene text eol=lf
*.uprefab text eol=lf
*.meta text eol=lf
*.luau text eol=lf
";

/// `umbara merge <base> <ours> <theirs> [<path>]`, as Git's merge driver (`%O %A %B %P`): the
/// merge is written over `ours`. Returns the exit code (0 merged; 1 with conflicts, ours kept
/// for them; 2 when the files can't be read, ours left as it was), or `None` if the
/// arguments aren't a merge.
pub fn merge_command(args: &[String]) -> Option<i32> {
    if args.get(1).map(String::as_str) != Some("merge") {
        return None;
    }
    let [base, ours, theirs] = [args.get(2)?, args.get(3)?, args.get(4)?];
    let shown = args.get(5).unwrap_or(ours);
    let read = |p: &str| std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"));
    let merged = (|| {
        let (b, o, t) = (read(base)?, read(ours)?, read(theirs)?);
        let (text, conflicts) = umbara_scene::merge::merge_text(&b, &o, &t)?;
        // With the line ends our copy has (Git may have checked it out with CRLF).
        let text = if o.contains("\r\n") {
            text.replace('\n', "\r\n")
        } else {
            text
        };
        Ok::<_, String>((text, conflicts))
    })();
    match merged {
        Ok((text, conflicts)) => {
            if let Err(e) = umbara_assets::write_atomic(ours, text) {
                eprintln!("umbara merge: {ours}: {e}");
                return Some(2);
            }
            for c in &conflicts {
                eprintln!("umbara merge: {shown}: conflict in {c}");
            }
            Some(i32::from(!conflicts.is_empty()))
        }
        Err(e) => {
            eprintln!("umbara merge: {shown}: {e}");
            Some(2)
        }
    }
}

/// Assets > Set Up Git Merging: writes what `.gitattributes` lacks and registers the merge
/// driver (this editor) in the repository's config. Returns what was done.
pub fn set_up_git(root: &Path, exe: &Path) -> Result<String, String> {
    let added = write_gitattributes(root)?;
    let git = |args: &[&str]| -> Result<String, String> {
        let out = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .map_err(|e| format!("git couldn't be run ({e}): is it installed?"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
        }
    };
    if git(&["rev-parse", "--git-dir"]).is_err() {
        return Err(format!(
            "{} isn't a Git repository: .gitattributes is ready; run `git init` there and set \
             up merging again",
            root.display()
        ));
    }
    git(&[
        "config",
        "merge.umbara.name",
        "Umbara scene and prefab merge",
    ])?;
    git(&["config", "merge.umbara.driver", &driver(exe)])?;
    Ok(if added {
        "Git merges scenes and prefabs through Umbara now (.gitattributes updated: commit it)"
            .to_owned()
    } else {
        "Git merges scenes and prefabs through Umbara now".to_owned()
    })
}

/// The merge driver's command: this editor, quoted, with Git's placeholders.
pub fn driver(exe: &Path) -> String {
    let exe = exe.to_string_lossy().replace('\\', "/");
    format!("\"{exe}\" merge %O %A %B %P")
}

/// Adds to `.gitattributes` the lines it lacks; whether it added any.
pub fn write_gitattributes(root: &Path) -> Result<bool, String> {
    let file = root.join(".gitattributes");
    let old = std::fs::read_to_string(&file).unwrap_or_default();
    let missing: Vec<&str> = GITATTRIBUTES
        .lines()
        .filter(|l| !l.starts_with('#') && !old.lines().any(|o| o.trim() == l.trim()))
        .collect();
    if missing.is_empty() {
        return Ok(false);
    }
    let text = if old.is_empty() {
        GITATTRIBUTES.to_owned()
    } else {
        let mut t = old.clone();
        if !t.ends_with('\n') {
            t.push('\n');
        }
        t.push_str(&missing.join("\n"));
        t.push('\n');
        t
    };
    umbara_assets::write_atomic(&file, text).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use umbara_scene::Scene;

    fn temp(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("umbara-vcs-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn the_merge_command_writes_over_ours() -> Result<(), String> {
        let dir = temp("merge");
        let mut base = Scene::new("t");
        base.spawn("Camera", None);
        let mut ours = Scene::from_data("t", &base.to_data());
        ours.spawn("A", None);
        let mut theirs = Scene::from_data("t", &base.to_data());
        theirs.spawn("B", None);
        let io = |e: std::io::Error| e.to_string();
        let path = |n: &str| dir.join(n).to_string_lossy().into_owned();
        std::fs::write(path("base"), base.to_ron()?).map_err(io)?;
        std::fs::write(path("ours"), ours.to_ron()?).map_err(io)?;
        std::fs::write(path("theirs"), theirs.to_ron()?).map_err(io)?;
        let args = |rest: &[String]| {
            ["umbara".to_owned(), "merge".to_owned()]
                .into_iter()
                .chain(rest.iter().cloned())
                .collect::<Vec<_>>()
        };
        let code = merge_command(&args(&[path("base"), path("ours"), path("theirs")]));
        assert_eq!(code, Some(0));
        let merged = Scene::from_ron("t", &std::fs::read_to_string(path("ours")).map_err(io)?)?;
        assert!(merged.find("A").is_some() && merged.find("B").is_some());
        // Our copy's line ends are kept.
        let crlf = ours.to_ron()?.replace('\n', "\r\n");
        std::fs::write(path("ours"), crlf).map_err(io)?;
        let code = merge_command(&args(&[path("base"), path("ours"), path("theirs")]));
        assert_eq!(code, Some(0));
        let text = std::fs::read_to_string(path("ours")).map_err(io)?;
        assert_eq!(text.matches('\n').count(), text.matches("\r\n").count());
        // Something that isn't a scene: ours stays as it was.
        std::fs::write(path("theirs"), "<<<<<<< not ron").map_err(io)?;
        let before = std::fs::read_to_string(path("ours")).map_err(io)?;
        let code = merge_command(&args(&[path("base"), path("ours"), path("theirs")]));
        assert_eq!(code, Some(2));
        assert_eq!(std::fs::read_to_string(path("ours")).map_err(io)?, before);
        assert_eq!(merge_command(&["umbara".to_owned()]), None);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn gitattributes_gets_only_what_it_lacks() -> Result<(), String> {
        let dir = temp("attrs");
        let file = dir.join(".gitattributes");
        std::fs::write(&file, "*.png binary\n*.uscene merge=umbara\n")
            .map_err(|e| e.to_string())?;
        assert!(write_gitattributes(&dir)?);
        let text = std::fs::read_to_string(&file).map_err(|e| e.to_string())?;
        assert!(text.starts_with("*.png binary\n"));
        assert_eq!(text.matches("*.uscene merge=umbara").count(), 1);
        assert!(text.contains("*.uprefab merge=umbara"));
        assert!(!write_gitattributes(&dir)?, "nothing more to add");
        assert_eq!(
            driver(Path::new("C:\\Program Files\\Umbara\\umbara.exe")),
            "\"C:/Program Files/Umbara/umbara.exe\" merge %O %A %B %P"
        );
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
