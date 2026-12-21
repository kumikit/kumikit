//! Test only: stands in for `ssh` and `wsl.exe` in the desktop shell's tests
//! (`KUMIKIT_SSH=<path to fake-ssh>`, `KUMIKIT_WSL=<path to fake-ssh>`).
//!
//! - SSH mode (`-T`, `-o <option>` pairs, `--`, `<destination>`, `<command>`): ignores the
//!   destination (failing on `denied`) and runs the command locally.
//! - WSL mode (`--list --quiet` or `-d <distro> --exec sh -c <command>`): lists fake distros
//!   or runs `<command>` locally (failing on `missing`).

use std::process::{Command, ExitCode};

#[allow(clippy::print_stdout, clippy::print_stderr)]
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.as_slice() == ["--list", "--quiet"] {
        println!("Ubuntu-24.04");
        println!("Debian");
        return ExitCode::SUCCESS;
    }
    if args.first().map(String::as_str) == Some("-d") {
        let Some(distro) = args.get(1) else {
            eprintln!("usage: fake-wsl -d distro --exec sh -c command");
            return ExitCode::from(1);
        };
        if distro == "missing" {
            eprintln!("There is no distribution with the supplied name.");
            return ExitCode::from(1);
        }
        let Some(sep) = args.iter().position(|a| a == "--exec") else {
            eprintln!("usage: fake-wsl -d distro --exec sh -c command");
            return ExitCode::from(1);
        };
        let rest = &args[sep + 1..];
        let command = match rest {
            [sh, flag, script] if sh == "sh" && flag == "-c" => script.as_str(),
            _ => {
                eprintln!("fake-wsl: expected `sh -c <command>`");
                return ExitCode::from(1);
            }
        };
        return run_words(command);
    }

    let mut i = 0;
    while i < args.len() && args[i] != "--" {
        i += if args[i] == "-o" { 2 } else { 1 };
    }
    let Some(destination) = args.get(i + 1) else {
        eprintln!("usage: fake-ssh [-T] [-o option]... -- destination command");
        return ExitCode::from(255);
    };
    if destination == "denied" {
        eprintln!("{destination}: Permission denied (publickey).");
        return ExitCode::from(255);
    }
    // ssh joins the command words with spaces for the remote shell; split them again.
    let command = args[i + 2..].join(" ");
    run_words(&command)
}

#[allow(clippy::print_stderr)]
fn run_words(command: &str) -> ExitCode {
    let mut words = command.split_whitespace();
    let Some(program) = words.next() else {
        eprintln!("fake-ssh: no remote command");
        return ExitCode::from(255);
    };
    match Command::new(program).args(words).status() {
        Ok(status) => ExitCode::from(u8::try_from(status.code().unwrap_or(1)).unwrap_or(1)),
        Err(e) => {
            eprintln!("bash: {program}: {e}");
            ExitCode::from(127)
        }
    }
}
