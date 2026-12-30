//! The rules are proved, but how a shell reads a line is written there by hand. Here the real shell gets
//! generated lines whose commands are all `echo` for `split_shell`: another program must never run.

use std::path::Path;
use std::process::{Command, Stdio};

use arce_base::permissions::split_shell;

#[cfg(not(windows))]
mod system {
    pub const SHELL: [&str; 2] = ["sh", "-c"];
    pub const MARKER: (&str, &str) = ("marker", "#!/bin/sh\n: > \"$RAN\"\n");
    pub const LINES: usize = 1500;
    /// Lines that run the marker, so that the check itself is checked.
    pub const RUNS: [&str; 2] = ["echo a; marker ", "echo a # it's\nmarker #'"];
}

#[cfg(windows)]
mod system {
    pub const SHELL: [&str; 2] = ["cmd", "/C"];
    pub const MARKER: (&str, &str) = ("marker.cmd", "@type nul > \"%RAN%\"\r\n");
    pub const LINES: usize = 300;
    pub const RUNS: [&str; 3] = ["echo a& marker ", "echo 'a & marker '", "echo \"a\\\" & marker "];
}

const PIECES: [&str; 40] = [
    "echo ", "echo ", " a", " marker ", "marker ", " ", "'", "'", "\"", "\"", "\\", "&", "&&", "|", ";", "\n", "\n", " #", "#", "$", "()",
    "(", ")", "{", "}", "`", "$(", "${ ", "${a:-", "${a}", "$[", "]", "\\\n", "\r", "\t", "^", "%", "%RAN%", ",", "=",
];

fn runs_the_marker(line: &str, folder: &Path) -> bool {
    let ran = folder.join("ran");
    let mut path = vec![folder.to_path_buf()];
    path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    Command::new(system::SHELL[0])
        .args([system::SHELL[1], line])
        .env("PATH", std::env::join_paths(path).unwrap())
        .env("RAN", &ran)
        .current_dir(folder)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    std::fs::remove_file(ran).is_ok()
}

#[test]
fn the_shell_runs_only_the_commands_that_were_split() {
    let folder = tempfile::tempdir().unwrap();
    let marker = folder.path().join(system::MARKER.0);
    std::fs::write(&marker, system::MARKER.1).unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(&marker, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    for line in system::RUNS {
        assert!(runs_the_marker(line, folder.path()), "{line:?}");
    }

    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut below = |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 16) as usize % bound
    };
    let mut tried = 0;
    while tried < system::LINES {
        let mut line = "echo ".to_string();
        for _ in 0..2 + below(9) {
            line += PIECES[below(PIECES.len())];
        }
        let is_echo = |c: &String| c == "echo" || c.starts_with("echo ");
        if line.contains("marker ") && split_shell(&line).is_some_and(|c| c.iter().all(is_echo)) {
            tried += 1;
            assert!(!runs_the_marker(&line, folder.path()), "{line:?}");
        }
    }
}
