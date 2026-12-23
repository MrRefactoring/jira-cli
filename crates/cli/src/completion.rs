use crate::{Cli, api, generated};
use clap::{Command, CommandFactory};
use std::collections::BTreeSet;

pub fn name() -> &'static str {
    if std::env::args_os().next().is_some_and(|arg| {
        std::path::Path::new(&arg)
            .file_stem()
            .is_some_and(|s| s == "jrs")
    }) {
        "jrs"
    } else {
        "jira"
    }
}

fn branch(name: &str, prefix: &str, words: &[String]) -> Command {
    let children = generated::catalog()
        .filter_map(|(key, _)| key.strip_prefix(prefix)?.split_whitespace().next())
        .collect::<BTreeSet<_>>();
    Command::new(name.to_owned()).subcommands(children.into_iter().map(|child| {
        if let Some((word, rest)) = words.split_first()
            && child == word
        {
            let key = format!("{prefix}{child}");
            if let Ok(op) = generated::find(&key) {
                return api::operation(&op);
            }
            return branch(child, &format!("{key} "), rest);
        }
        Command::new(child)
    }))
}

pub fn complete() {
    let name = name();
    clap_complete::CompleteEnv::with_factory(|| {
        let words: Vec<_> = std::env::args_os()
            .skip_while(|s| s != "api")
            .skip(1)
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        Cli::command()
            .name(name)
            .mut_subcommand("api", |_| branch("api", "", &words))
    })
    .var("JIRA_COMPLETE")
    .bin(name)
    .completer(name)
    .complete();
}

mod install;

#[derive(clap::Args)]
pub struct Options {
    #[arg(
        value_name = "SHELL|ACTION",
        value_parser=["bash","zsh","fish","powershell","elvish","install","status","uninstall"],
        help = "Shell name, install, status or uninstall"
    )]
    action: String,
    #[arg(
        long,
        value_enum,
        help = "Override the detected shell for install, status or uninstall"
    )]
    shell: Option<clap_complete::Shell>,
    #[arg(long, help = "Generate a dynamic script for the specified shell")]
    dynamic: bool,
    #[arg(
        long,
        help = "Also load Bash completions from .bashrc if bash-completion is unavailable"
    )]
    activate: bool,
    #[arg(long, hide = true)]
    automatic: bool,
}

fn registration(shell: &str, bin: &str) -> crate::Result<String> {
    if shell == "powershell" {
        return Ok(include_str!("completion/register.ps1").replace("__BIN__", bin));
    }
    let shells = clap_complete::env::Shells::builtins();
    let adapter = shells.completer(shell).ok_or("Unsupported shell")?;
    let mut buffer = Vec::new();
    adapter.write_registration("JIRA_COMPLETE", bin, bin, bin, &mut buffer)?;
    let mut script = String::from_utf8(buffer)?;
    if shell == "zsh" {
        script.push_str(&format!("\nif [[ ${{funcstack[1]}} == _{bin} ]]; then _clap_dynamic_completer_{bin} \"$@\"; fi\n"));
    }
    Ok(script)
}

pub fn run(cli: &Cli, options: &Options) -> crate::Result<()> {
    use clap::ValueEnum;
    use std::io::Write;
    if matches!(options.action.as_str(), "install" | "uninstall" | "status") {
        if options.dynamic || (options.automatic && options.action != "install") {
            return Err("Invalid completion management options".into());
        }
        let result = install::manage(cli, options)?;
        return crate::emit(&result, cli.compact);
    }
    if options.shell.is_some() || options.activate || options.automatic {
        return Err("Use completion install, status or uninstall".into());
    }
    let shell = clap_complete::Shell::from_str(&options.action, false)?;
    let name = name();
    if options.dynamic {
        std::io::stdout().write_all(registration(&options.action, name)?.as_bytes())?;
    } else {
        clap_complete::generate(shell, &mut Cli::command(), name, &mut std::io::stdout());
    }
    Ok(())
}

pub fn on_first_run(cli: &Cli) {
    if !cli.interactive()
        || cli.dry_run
        || matches!(&cli.cmd,crate::Cmd::Init(options) if options.ci)
        || cli.no_config
        || matches!(
            cli.cmd,
            crate::Cmd::Completion(_)
                | crate::Cmd::Doctor(_)
                | crate::Cmd::Schema { .. }
                | crate::Cmd::Config { .. }
                | crate::Cmd::Migrate(_)
        )
    {
        return;
    }
    if std::env::current_exe()
        .ok()
        .and_then(|exe| {
            exe.parent()?
                .parent()
                .map(|dir| dir.join("share/jira-rs-cli/brew"))
        })
        .is_some_and(|p| p.is_file())
    {
        return;
    }
    let options = Options {
        action: "install".into(),
        shell: None,
        dynamic: false,
        activate: false,
        automatic: true,
    };
    if let Err(e) = install::manage(cli, &options) {
        eprintln!("Shell completion setup skipped. {e}");
    }
}
