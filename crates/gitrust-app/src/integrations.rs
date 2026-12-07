use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
    process::Command,
};

use gitrust_core::workspaces::DesktopTool;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Platform {
    Linux,
    Mac,
    Windows,
    Other,
}

const fn platform() -> Platform {
    if cfg!(target_os = "linux") {
        Platform::Linux
    } else if cfg!(target_os = "macos") {
        Platform::Mac
    } else if cfg!(windows) {
        Platform::Windows
    } else {
        Platform::Other
    }
}

#[derive(Clone, Copy)]
struct Candidate {
    name: &'static str,
    path: &'static str,
}

const fn candidate(name: &'static str, path: &'static str) -> Candidate {
    Candidate { name, path }
}

const LINUX_EDITORS: &[Candidate] = &[
    candidate("Visual Studio Code", "code"),
    candidate("VS Code Insiders", "code-insiders"),
    candidate("VSCodium", "codium"),
    candidate("Cursor", "cursor"),
    candidate("Zed", "zed"),
    candidate("Sublime Text", "subl"),
    candidate("IntelliJ IDEA", "idea"),
    candidate("PyCharm", "pycharm"),
    candidate("WebStorm", "webstorm"),
    candidate("Kate", "kate"),
    candidate("GNOME Text Editor", "gnome-text-editor"),
    candidate("Neovim", "neovide"),
];
const LINUX_TERMINALS: &[Candidate] = &[
    candidate("Ptyxis", "ptyxis"),
    candidate("GNOME Console", "kgx"),
    candidate("GNOME Terminal", "gnome-terminal"),
    candidate("Konsole", "konsole"),
    candidate("Alacritty", "alacritty"),
    candidate("Kitty", "kitty"),
    candidate("Ghostty", "ghostty"),
    candidate("WezTerm", "wezterm"),
    candidate("Xfce Terminal", "xfce4-terminal"),
];
const FLATPAK_EDITORS: &[Candidate] = &[
    candidate("Visual Studio Code", "com.visualstudio.code"),
    candidate("VSCodium", "com.vscodium.codium"),
    candidate("IntelliJ IDEA", "com.jetbrains.IntelliJ-IDEA-Community"),
    candidate("Kate", "org.kde.kate"),
    candidate("GNOME Text Editor", "org.gnome.TextEditor"),
    candidate("Neovim", "com.neovide.neovide"),
];
const FLATPAK_TERMINALS: &[Candidate] = &[
    candidate("Ptyxis", "app.devsuite.Ptyxis"),
    candidate("Konsole", "org.kde.konsole"),
    candidate("WezTerm", "org.wezfurlong.wezterm"),
];
const MAC_EDITORS: &[Candidate] = &[
    candidate("Visual Studio Code", "Visual Studio Code.app"),
    candidate("VS Code Insiders", "Visual Studio Code - Insiders.app"),
    candidate("VSCodium", "VSCodium.app"),
    candidate("Cursor", "Cursor.app"),
    candidate("Zed", "Zed.app"),
    candidate("Sublime Text", "Sublime Text.app"),
    candidate("IntelliJ IDEA", "IntelliJ IDEA.app"),
    candidate("PyCharm", "PyCharm.app"),
    candidate("WebStorm", "WebStorm.app"),
    candidate("Kate", "kate.app"),
    candidate("Neovim", "Neovide.app"),
];
const MAC_TERMINALS: &[Candidate] = &[
    candidate("Terminal", "Terminal.app"),
    candidate("iTerm2", "iTerm.app"),
    candidate("Alacritty", "Alacritty.app"),
    candidate("Kitty", "kitty.app"),
    candidate("Ghostty", "Ghostty.app"),
    candidate("WezTerm", "WezTerm.app"),
];
const WINDOWS_EDITORS: &[Candidate] = &[
    candidate("Visual Studio Code", "Microsoft VS Code/Code.exe"),
    candidate("Visual Studio Code", "Programs/Microsoft VS Code/Code.exe"),
    candidate(
        "VS Code Insiders",
        "Programs/Microsoft VS Code Insiders/Code - Insiders.exe",
    ),
    candidate("VSCodium", "VSCodium/VSCodium.exe"),
    candidate("Cursor", "Programs/cursor/Cursor.exe"),
    candidate("Zed", "Programs/Zed/Zed.exe"),
    candidate("Sublime Text", "Sublime Text/sublime_text.exe"),
    candidate("Kate", "Kate/bin/kate.exe"),
    candidate("Neovim", "Neovim/bin/nvim.exe"),
    candidate("IntelliJ IDEA", "bin/idea64.exe"),
    candidate("PyCharm", "bin/pycharm64.exe"),
    candidate("WebStorm", "bin/webstorm64.exe"),
];
const WINDOWS_TERMINALS: &[Candidate] = &[
    candidate("Windows Terminal", "Microsoft/WindowsApps/wt.exe"),
    candidate("PowerShell", "PowerShell/7/pwsh.exe"),
    candidate(
        "Windows PowerShell",
        "System32/WindowsPowerShell/v1.0/powershell.exe",
    ),
    candidate("Git Bash", "Git/git-bash.exe"),
];

struct Tool {
    name: String,
    path: PathBuf,
    bundle: bool,
}

fn roots(kind: Platform) -> Vec<PathBuf> {
    let environment_path = |key| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let mut dirs = match kind {
        Platform::Linux => [
            "/usr/local/bin",
            "/usr/bin",
            "/bin",
            "/snap/bin",
            "/var/lib/flatpak/exports/bin",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect(),
        Platform::Mac => ["/System/Applications/Utilities", "/Applications"]
            .into_iter()
            .map(PathBuf::from)
            .collect(),
        Platform::Windows => [
            "LOCALAPPDATA",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "SystemRoot",
        ]
        .into_iter()
        .filter_map(environment_path)
        .collect(),
        Platform::Other => Vec::new(),
    };
    if let Some(home) = environment_path("HOME") {
        match kind {
            Platform::Linux => {
                dirs.push(home.join(".local/bin"));
                dirs.push(home.join(".local/share/flatpak/exports/bin"));
            }
            Platform::Mac => dirs.push(home.join("Applications")),
            _ => {}
        }
    }
    if kind == Platform::Windows {
        let mut jetbrains: Vec<_> = dirs
            .iter()
            .flat_map(|root| {
                std::fs::read_dir(root.join("JetBrains"))
                    .into_iter()
                    .flatten()
                    .take(128)
                    .filter_map(Result::ok)
                    .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                    .map(|entry| entry.path())
            })
            .collect();
        jetbrains.sort_unstable_by(|a, b| b.cmp(a));
        dirs.extend(jetbrains);
    }
    dirs
}

fn executable(path: &Path) -> bool {
    fs_metadata_executable(path).unwrap_or(false)
}

fn fs_metadata_executable(path: &Path) -> io::Result<bool> {
    let meta = path.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        Ok(meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        Ok(meta.is_file()
            && path
                .extension()
                .and_then(OsStr::to_str)
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")))
    }
}

fn detect(
    tool: DesktopTool,
    kind: Platform,
    dirs: &[PathBuf],
    exists: impl Fn(&Path, bool) -> bool,
) -> Option<Tool> {
    let candidates = match (kind, tool) {
        (Platform::Linux, DesktopTool::Editor) => LINUX_EDITORS,
        (Platform::Linux, DesktopTool::Terminal) => LINUX_TERMINALS,
        (Platform::Mac, DesktopTool::Editor) => MAC_EDITORS,
        (Platform::Mac, DesktopTool::Terminal) => MAC_TERMINALS,
        (Platform::Windows, DesktopTool::Editor) => WINDOWS_EDITORS,
        (Platform::Windows, DesktopTool::Terminal) => WINDOWS_TERMINALS,
        (Platform::Other, _) => return None,
    };
    let bundle = kind == Platform::Mac;
    let source = |entries: &[Candidate]| {
        entries.iter().find_map(|candidate| {
            dirs.iter()
                .filter(|directory| directory.is_absolute())
                .map(|directory| directory.join(candidate.path))
                .find(|path| exists(path, bundle))
                .map(|path| Tool {
                    name: candidate.name.into(),
                    path,
                    bundle,
                })
        })
    };
    source(candidates).or_else(|| {
        if kind != Platform::Linux {
            return None;
        }
        source(match tool {
            DesktopTool::Editor => FLATPAK_EDITORS,
            DesktopTool::Terminal => FLATPAK_TERMINALS,
        })
    })
}

fn resolve(tool: DesktopTool, custom: Option<&Path>) -> Option<Tool> {
    if let Some(path) = custom {
        let bundle = platform() == Platform::Mac && path.extension() == Some(OsStr::new("app"));
        if !path.is_absolute() || !usable(path, bundle) {
            return None;
        }
        return Some(Tool {
            name: path.file_stem()?.to_string_lossy().into_owned(),
            path: path.to_owned(),
            bundle,
        });
    }
    detect(tool, platform(), &roots(platform()), usable)
}

fn usable(path: &Path, bundle: bool) -> bool {
    if bundle {
        path.is_dir() && path.join("Contents/Info.plist").is_file()
    } else {
        executable(path)
    }
}

pub(crate) fn tool_name(tool: DesktopTool, custom: Option<&Path>) -> Option<String> {
    resolve(tool, custom).map(|tool| tool.name)
}

fn command(tool: DesktopTool, selection: &Tool, target: &Path) -> Command {
    let cwd = if target.is_dir() {
        target
    } else {
        target.parent().unwrap_or(target)
    };
    if selection.bundle {
        let mut cmd = Command::new("/usr/bin/open");
        cmd.arg("-a")
            .arg(&selection.path)
            .arg("--")
            .arg(target)
            .current_dir(cwd);
        return cmd;
    }
    let mut cmd = Command::new(&selection.path);
    cmd.current_dir(cwd);
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_CONFIG",
        "GIT_CONFIG_COUNT",
        "LD_PRELOAD",
        "DYLD_INSERT_LIBRARIES",
    ] {
        cmd.env_remove(key);
    }
    if tool == DesktopTool::Editor {
        cmd.arg(target.as_os_str());
    } else if selection.path.file_name() == Some(OsStr::new("wt.exe")) {
        cmd.arg("-d").arg(target.as_os_str());
    }
    cmd
}

pub(crate) fn launch(tool: DesktopTool, target: &Path, custom: Option<&Path>) -> io::Result<()> {
    let target = target.canonicalize()?;
    if !(target.is_dir() || (tool == DesktopTool::Editor && target.is_file())) {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    let selection = resolve(tool, custom).ok_or(io::ErrorKind::NotFound)?;
    crate::desktop_processes::launch(&mut command(tool, &selection, &target))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_catalogs_detect_apps_and_flatpak_exports() {
        let directory = std::env::temp_dir().join("gitrust-fake-install");
        for (kind, tool, relative, expected, bundle) in [
            (
                Platform::Linux,
                DesktopTool::Terminal,
                "ptyxis",
                "Ptyxis",
                false,
            ),
            (
                Platform::Linux,
                DesktopTool::Terminal,
                "ghostty",
                "Ghostty",
                false,
            ),
            (
                Platform::Linux,
                DesktopTool::Editor,
                "com.vscodium.codium",
                "VSCodium",
                false,
            ),
            (
                Platform::Mac,
                DesktopTool::Terminal,
                "iTerm.app",
                "iTerm2",
                true,
            ),
            (Platform::Mac, DesktopTool::Editor, "Zed.app", "Zed", true),
            (
                Platform::Windows,
                DesktopTool::Terminal,
                "Git/git-bash.exe",
                "Git Bash",
                false,
            ),
            (
                Platform::Windows,
                DesktopTool::Editor,
                "Programs/cursor/Cursor.exe",
                "Cursor",
                false,
            ),
        ] {
            let selection = detect(tool, kind, std::slice::from_ref(&directory), |path, app| {
                path == directory.join(relative) && app == bundle
            })
            .expect("catalog match");
            assert_eq!(selection.name, expected);
            assert_eq!(selection.bundle, bundle);
        }
    }

    #[test]
    fn custom_editor_receives_one_literal_os_argument() {
        let dir = tempfile::tempdir().expect("target directory");
        let target = dir.path().join("file ; $.txt");
        let executable = dir.path().join("custom application");
        let selection = Tool {
            name: "custom".into(),
            path: executable.clone(),
            bundle: false,
        };
        let cmd = command(DesktopTool::Editor, &selection, &target);
        assert_eq!(cmd.get_program(), executable.as_os_str());
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), vec![target.as_os_str()]);
        assert_eq!(cmd.get_current_dir(), Some(dir.path()));
    }
}
