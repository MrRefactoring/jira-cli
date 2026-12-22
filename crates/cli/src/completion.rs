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
                return api::parser(&op).name(child);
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
