//! Things that differ per operating system.

use std::path::PathBuf;
use std::process::Command;

/// Quote one argument for a POSIX shell.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Opens the system terminal running `kubectl exec -it` into a container,
/// for full-screen programs the built-in shell can't show.
pub fn open_terminal_shell(kubectl: &str, context: &str, ns: &str, pod: &str, container: Option<&str>) -> Result<(), String> {
    let mut args = vec![
        "--context".to_string(),
        context.to_string(),
        "-n".into(),
        ns.into(),
        "exec".into(),
        "-it".into(),
        pod.into(),
    ];
    if let Some(c) = container {
        args.push("-c".into());
        args.push(c.into());
    }
    args.push("--".into());
    args.push("sh".into());
    args.push("-c".into());
    args.push("command -v bash >/dev/null && exec bash || exec sh".into());

    #[cfg(target_os = "windows")]
    {
        let quoted: Vec<String> = args.iter().map(|a| format!("\"{}\"", a.replace('"', "\\\""))).collect();
        let line = format!("{} {}", kubectl, quoted.join(" "));
        return Command::new("cmd")
            .args(["/C", "start", "K9sCraft shell", "cmd", "/K", &line])
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string());
    }

    #[cfg(not(target_os = "windows"))]
    {
        let line = format!("{} {}", sh_quote(kubectl), args.iter().map(|a| sh_quote(a)).collect::<Vec<_>>().join(" "));
        #[cfg(target_os = "macos")]
        {
            let script = line.replace('\\', "\\\\").replace('"', "\\\"");
            return Command::new("osascript")
                .args([
                    "-e",
                    &format!("tell application \"Terminal\" to do script \"{script}\""),
                    "-e",
                    "tell application \"Terminal\" to activate",
                ])
                .spawn()
                .map(|_| ())
                .map_err(|e| e.to_string());
        }
        #[cfg(not(target_os = "macos"))]
        {
            let candidates: [(&str, &[&str]); 6] = [
                ("x-terminal-emulator", &["-e", "sh", "-c"]),
                ("gnome-terminal", &["--", "sh", "-c"]),
                ("konsole", &["-e", "sh", "-c"]),
                ("xfce4-terminal", &["-x", "sh", "-c"]),
                ("alacritty", &["-e", "sh", "-c"]),
                ("xterm", &["-e", "sh", "-c"]),
            ];
            for (term, pre) in candidates {
                let mut cmd = Command::new(term);
                cmd.args(pre).arg(&line);
                if cmd.spawn().is_ok() {
                    return Ok(());
                }
            }
            return Err("No terminal program found (tried x-terminal-emulator, gnome-terminal, konsole, xterm…)".into());
        }
    }
}

/// Where saved tables and logs go: Downloads/K9sCraft.
pub fn save_dir() -> PathBuf {
    let base = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_else(std::env::temp_dir);
    base.join("K9sCraft")
}

pub fn save_file(stem: &str, ext: &str, content: &str) -> Result<PathBuf, String> {
    let dir = save_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let safe: String = stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' })
        .collect();
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let path = dir.join(format!("{safe}-{stamp}.{ext}"));
    std::fs::write(&path, content).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Shows a folder in Finder / Explorer / the file manager.
pub fn reveal(path: &std::path::Path) {
    #[cfg(target_os = "macos")]
    let _ = Command::new("open").arg(path).spawn();
    #[cfg(target_os = "windows")]
    let _ = Command::new("explorer").arg(path).spawn();
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let _ = Command::new("xdg-open").arg(path).spawn();
}
