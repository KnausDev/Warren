//! Adding Warren's MCP server to AI assistants with one click.

use std::fs;
use std::io;
use std::path::Path;

use serde_json::json;

/// An assistant Warren can add itself to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Assistant {
    ClaudeDesktop,
    ClaudeCode,
    Codex,
}

impl Assistant {
    pub const ALL: [Self; 3] = [Self::ClaudeDesktop, Self::ClaudeCode, Self::Codex];

    pub fn name(self) -> &'static str {
        match self {
            Self::ClaudeDesktop => "Claude Desktop",
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
        }
    }

    /// The command line that adds Warren, for assistants that have one.
    /// `exe` is the program that serves MCP with `--mcp`.
    pub fn command(self, exe: &Path) -> Option<Vec<String>> {
        let exe = exe.to_string_lossy().into_owned();
        let words: &[&str] = match self {
            Self::ClaudeDesktop => return None,
            Self::ClaudeCode => &["claude", "mcp", "add", "--scope", "user", "warren", "--"],
            Self::Codex => &["codex", "mcp", "add", "warren", "--"],
        };
        let mut command: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
        command.push(exe);
        command.push("--mcp".to_owned());
        Some(command)
    }
}

/// The command as the user would type it in a terminal.
pub fn shell_line(command: &[String]) -> String {
    command
        .iter()
        .map(|word| {
            if word.contains([' ', '\t']) {
                format!("\"{word}\"")
            } else {
                word.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Writes a Claude Desktop extension (`.mcpb`) that runs a copy of `exe`
/// with `--mcp`. Opening the file installs it, after Claude asks the user.
pub fn write_bundle(exe: &Path, out: &Path) -> io::Result<()> {
    let manifest = json!({
        "manifest_version": "0.3",
        "name": "warren",
        "display_name": "Warren Workspaces",
        "version": env!("CARGO_PKG_VERSION"),
        "description": "Create and edit Warren projects: what opens on each project's own desktop.",
        "author": { "name": "Warren" },
        "repository": { "type": "git", "url": env!("CARGO_PKG_REPOSITORY") },
        "license": env!("CARGO_PKG_LICENSE"),
        "server": {
            "type": "binary",
            "entry_point": "server/warren.exe",
            "mcp_config": {
                "command": "${__dirname}/server/warren.exe",
                "args": ["--mcp"],
            },
        },
        "tools": [
            { "name": "config_reference", "description": "How Warren projects are written" },
            { "name": "list_projects", "description": "The user's projects" },
            { "name": "get_project", "description": "Read a project" },
            { "name": "save_project", "description": "Create or replace a project" },
            { "name": "delete_project", "description": "Delete a project (recoverable)" },
            { "name": "list_programs", "description": "Favorite and installed programs" },
            { "name": "list_ssh_hosts", "description": "SSH host aliases" },
            { "name": "list_burrow_tunnels", "description": "Burrow SSH tunnels" },
            { "name": "workspace_status", "description": "What is open now" },
            { "name": "switch_project", "description": "Switch to a project" },
            { "name": "stop_project", "description": "Stop a project" },
        ],
        "compatibility": { "platforms": ["win32"] },
    });
    let manifest = serde_json::to_vec_pretty(&manifest).map_err(io::Error::other)?;
    let program = fs::read(exe)?;
    let zip = zip_stored(&[
        ("manifest.json", manifest.as_slice()),
        ("server/warren.exe", program.as_slice()),
    ])?;
    if let Some(dir) = out.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(out, zip)
}

/// A zip archive of uncompressed files. Enough for a bundle, without a
/// compression library.
fn zip_stored(files: &[(&str, &[u8])]) -> io::Result<Vec<u8>> {
    let too_big = || io::Error::other("file too big for a zip without ZIP64");
    let mut zip = Vec::new();
    let mut directory = Vec::new();
    for (name, data) in files {
        let offset = u32::try_from(zip.len()).map_err(|_| too_big())?;
        let size = u32::try_from(data.len()).map_err(|_| too_big())?;
        let name_len = u16::try_from(name.len()).map_err(|_| too_big())?;
        let crc = crc32(data);
        // Version 2.0, no flags, stored, no time (1980-01-01).
        let common = |out: &mut Vec<u8>| {
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0x21u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&name_len.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
        };
        zip.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        common(&mut zip);
        zip.extend_from_slice(name.as_bytes());
        zip.extend_from_slice(data);

        directory.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        directory.extend_from_slice(&20u16.to_le_bytes());
        common(&mut directory);
        // Comment length, disk, internal and external attributes.
        directory.extend_from_slice(&[0; 2 + 2 + 2 + 4]);
        directory.extend_from_slice(&offset.to_le_bytes());
        directory.extend_from_slice(name.as_bytes());
    }
    let start = u32::try_from(zip.len()).map_err(|_| too_big())?;
    let length = u32::try_from(directory.len()).map_err(|_| too_big())?;
    let count = u16::try_from(files.len()).map_err(|_| too_big())?;
    zip.extend_from_slice(&directory);
    zip.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    zip.extend_from_slice(&[0; 4]);
    zip.extend_from_slice(&count.to_le_bytes());
    zip.extend_from_slice(&count.to_le_bytes());
    zip.extend_from_slice(&length.to_le_bytes());
    zip.extend_from_slice(&start.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());
    Ok(zip)
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::process::Command;

    use super::*;

    #[test]
    fn crc_matches_the_standard() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn commands_add_warren_by_its_path() {
        let exe = PathBuf::from(r"C:\Program Files\Warren\warren-app.exe");
        let line = Assistant::ClaudeCode
            .command(&exe)
            .map(|c| shell_line(&c))
            .unwrap_or_default();
        assert_eq!(
            line,
            r#"claude mcp add --scope user warren -- "C:\Program Files\Warren\warren-app.exe" --mcp"#
        );
        assert!(Assistant::ClaudeDesktop.command(&exe).is_none());
    }

    #[test]
    fn the_bundle_is_a_zip_others_can_read() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("warren-bundle-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)?;
        let exe = dir.join("fake.exe");
        fs::write(&exe, b"MZ not really a program")?;
        let bundle = dir.join("out").join("warren.mcpb");
        write_bundle(&exe, &bundle)?;
        // `unzip -t` checks every CRC; skip where it isn't installed.
        if let Ok(output) = Command::new("unzip").arg("-t").arg(&bundle).output() {
            let text = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success(), "{text}");
            assert!(text.contains("manifest.json") && text.contains("server/warren.exe"));
        }
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }
}
