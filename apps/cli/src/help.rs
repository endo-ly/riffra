//! Help and usage texts of the command line.

use crate::args::Cli;
use clap::{Arg, Command, CommandFactory, FromArgMatches};
use std::ffi::OsString;

/// Top-level commands by the work they serve, in the order `riffra --help` lists them.
const COMMAND_GROUPS: [(&str, &[&str]); 4] = [
    (
        "Score, render, and measure",
        &[
            "score", "project", "history", "render", "analysis", "job", "audition",
        ],
    ),
    (
        "Edit the Project directly",
        &[
            "session",
            "track",
            "mixer",
            "music",
            "clip",
            "automation",
            "instrument",
            "effect",
            "device",
            "plugin",
            "asset",
            "missing",
        ],
    ),
    (
        "Play, record, and configure audio",
        &["transport", "record", "midi", "audio"],
    ),
    (
        "Run and connect to a Host",
        &["host", "serve", "mcp", "web"],
    ),
];

/// The main commands with their common flags, which open `riffra --help`.
const MAIN_COMMANDS: &str = "\
riffra --attach COMMAND          run on the open Desktop app or `riffra serve`
riffra --data-root DIR COMMAND   edit a data root without a Host (no render, analysis, or playback)

TRACK and BUS take an ID or the name in the Score, such as `riff` or `drums`.
Lists take `a,b` or a repeated flag. [..] is optional. Positions are bar:beat; the end is exclusive.
RANGE is `--section NAME --occurrence N` or `--start 9:1 --end 17:1`; omit it for the whole song.
Render and analysis return a Job; `--wait` returns the finished result instead.

Score
  score spec [--topic pitch,pattern]       language spec; omit --topic for a topic list
  score spec --topic effects               parameters, ranges, and defaults of the native effects
  score validate PATH                      check a file without a Project
  score inspect PATH [--events]            sections, instruments, and notes the file expands to
  project import-score PATH                create a Project linked to the file
  project rebuild-score                    update the Project after editing the file
  history diff --from score-base --to head
                                           Project changes the file does not have

Render (each result has a renderId and its loudness)
  render start [RANGE] [--output FILE.wav] --wait
                                           the mix
  render capture --master --all-tracks --all-buses [RANGE] [--output DIR] --wait
                                           mix, stems, and buses in one pass
  render capture --track-id TRACK,TRACK --bus-id BUS [RANGE] --wait
                                           selected outputs
  render stems --all-tracks [RANGE] [--output DIR] --wait
                                           stems for `render remix`
  render remix --render-id STEMS_ID [--track TRACK=DB] [--pan TRACK=PAN] [RANGE] --wait
                                           the mix again from stems, without instruments;
                                           omit RANGE for everything the stems cover
  render list                              saved Renders

Analysis
  analysis levels --render-id ID --grid 1/1 [--source track:TRACK] --wait
                                           RMS and peak per grid step
  job wait JOB_ID                          result of a Job started without --wait

Project
  project list                             Projects and their ids
  project open PROJECT_ID                  switch the active Project
  session inspect [--track-id TRACK]       tracks, clips, and sections
  mixer get                                buses, sends, sidechains, and effects
  project export-visual DIR [--with-audio]
                                           snapshot and renderer for a video

Edit
  track update --track-id TRACK --gain-db DB
                                           level, pan, name, mute, and solo
  effect add --track-id TRACK --native-type compressor --native-mode clean
                                           effect on a Track, --bus-id BUS, or --master
  device parameter list --track-id TRACK --device-id ID
                                           parameters of an effect and their current values
  session apply --file OPERATIONS.jsonl    many edits as one change
  history undo                             return to the previous revision

Play
  transport play                           play from the current position
  transport stop                           stop playback

`riffra GROUP --help`, such as `riffra render --help`, lists the flags of every command in GROUP.";

/// Puts the command list, given as `after-help`, ahead of the options.
const HELP_TEMPLATE: &str =
    "{about-with-newline}\n{usage-heading} {usage}{after-help}\nOptions:\n{options}";

/// Parses the command line.
///
/// # Errors
/// Returns the clap error to print; a usage error lists the flags of the command it occurred in.
pub fn parse(args: &[OsString]) -> Result<Cli, clap::Error> {
    command()
        .try_get_matches_from(args)
        .and_then(|matches| Cli::from_arg_matches(&matches))
        .map_err(|error| {
            if !error.use_stderr() {
                return error;
            }
            let path = command_path(args);
            with_usage(command(), &path, usage(args))
                .try_get_matches_from(args)
                .err()
                .unwrap_or(error)
        })
}

/// Returns the usage of the command `args` select, with its flags or subcommands.
pub fn usage(args: &[OsString]) -> String {
    let root = command();
    let path = command_path(args);
    let selected = path.iter().fold(&root, |command, name| {
        command
            .find_subcommand(name)
            .expect("the path names existing commands")
    });
    let subcommands = selected
        .get_subcommands()
        .map(Command::get_name)
        .collect::<Vec<_>>();
    let parts = if subcommands.is_empty() {
        flags(selected)
    } else {
        vec![format!("<{}>", subcommands.join("|"))]
    };
    std::iter::once("riffra".to_owned())
        .chain(path)
        .chain(parts)
        .collect::<Vec<_>>()
        .join(" ")
}

fn command() -> Command {
    let command = Cli::command();
    let width = COMMAND_GROUPS
        .iter()
        .flat_map(|(_, names)| names.iter())
        .map(|name| name.len())
        .max()
        .unwrap_or_default();
    let mut help = format!("{MAIN_COMMANDS}\n\nAll command groups\n");
    for (heading, names) in COMMAND_GROUPS {
        help.push_str(&format!("\n{heading}:\n"));
        for name in names {
            let about = command.find_subcommand(name).map(about).unwrap_or_default();
            help.push_str(&format!("  {name:width$}  {about}\n"));
        }
    }
    command
        .mut_subcommands(with_command_list)
        .after_help(help)
        .help_template(HELP_TEMPLATE)
}

/// Lists every command below a group with its flags in the help of the group.
fn with_command_list(command: Command) -> Command {
    if !command.has_subcommands() {
        return command;
    }
    let mut list = String::from("Commands:\n");
    push_commands(&command, "", &mut list);
    command
        .mut_subcommands(with_command_list)
        .after_help(list)
        .help_template(HELP_TEMPLATE)
}

fn push_commands(group: &Command, prefix: &str, list: &mut String) {
    for command in group.get_subcommands() {
        let name = format!("{prefix}{}", command.get_name());
        if command.has_subcommands() {
            push_commands(command, &format!("{name} "), list);
        } else {
            let line = std::iter::once(name)
                .chain(flags(command))
                .collect::<Vec<_>>()
                .join(" ");
            list.push_str(&format!("  {line}\n      {}\n", about(command)));
        }
    }
}

fn about(command: &Command) -> String {
    command
        .get_about()
        .map(ToString::to_string)
        .unwrap_or_default()
}

/// Returns the flags and values `command` itself declares, with the choices of
/// a required group as one entry.
fn flags(command: &Command) -> Vec<String> {
    let mut parts = Vec::new();
    for arg in command.get_arguments() {
        let group = command
            .get_groups()
            .filter(|group| group.is_required_set())
            .map(|group| group.get_args().collect::<Vec<_>>())
            .find(|members| members.contains(&arg.get_id()));
        match group {
            None if arg.is_required_set() => parts.push(argument_usage(arg)),
            None => parts.push(format!("[{}]", argument_usage(arg))),
            Some(members) if members[0] == arg.get_id() => {
                let choices = command
                    .get_arguments()
                    .filter(|arg| members.contains(&arg.get_id()))
                    .map(argument_usage)
                    .collect::<Vec<_>>();
                parts.push(format!("<{}>", choices.join("|")));
            }
            Some(_) => {}
        }
    }
    parts
}

/// Finds the names of the commands `args` select, skipping the values of options.
fn command_path(args: &[OsString]) -> Vec<String> {
    let root = command();
    let mut current = &root;
    let mut path = Vec::new();
    let mut args = args.iter().skip(1).map(|arg| arg.to_string_lossy());
    while let Some(arg) = args.next() {
        if let Some(name) = arg.strip_prefix("--") {
            if root
                .get_arguments()
                .chain(current.get_arguments())
                .any(|option| option.get_long() == Some(name) && option.get_action().takes_values())
            {
                args.next();
            }
        } else if let Some(subcommand) = current.find_subcommand(arg.as_ref()) {
            path.push(subcommand.get_name().to_owned());
            current = subcommand;
        }
    }
    path
}

fn with_usage(command: Command, path: &[String], usage: String) -> Command {
    match path.split_first() {
        Some((name, rest)) => {
            command.mut_subcommand(name, |command| with_usage(command, rest, usage))
        }
        None => command.override_usage(usage),
    }
}

fn argument_usage(arg: &Arg) -> String {
    let values = arg
        .get_possible_values()
        .iter()
        .map(|value| value.get_name().to_owned())
        .collect::<Vec<_>>();
    let value = if values.is_empty() {
        arg.get_value_names()
            .and_then(|names| names.first())
            .map_or_else(|| arg.get_id().to_string(), ToString::to_string)
    } else {
        values.join("|")
    };
    let usage = match arg.get_long() {
        Some(long) if arg.get_action().takes_values() => format!("--{long} <{value}>"),
        Some(long) => format!("--{long}"),
        None => format!("<{value}>"),
    };
    if arg.get_value_delimiter().is_some() {
        format!("{usage}[,...]")
    } else {
        usage
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<OsString> {
        line.split_whitespace().map(OsString::from).collect()
    }

    #[test]
    fn every_command_is_listed_in_one_group() {
        // Arrange
        let command = Cli::command();
        let mut expected = command
            .get_subcommands()
            .map(Command::get_name)
            .collect::<Vec<_>>();

        // Act
        let mut grouped = COMMAND_GROUPS
            .iter()
            .flat_map(|(_, names)| names.iter().copied())
            .collect::<Vec<_>>();

        // Assert
        expected.sort_unstable();
        grouped.sort_unstable();
        assert_eq!(grouped, expected);
    }

    #[test]
    fn main_commands_stay_short_and_name_existing_commands_and_flags() {
        assert!(MAIN_COMMANDS.lines().count() <= 65);
        assert!(MAIN_COMMANDS.lines().all(|line| line.len() <= 100));
        let examples = MAIN_COMMANDS.lines().filter_map(|line| {
            let line = line.strip_prefix("  ")?;
            (!line.starts_with(' ')).then(|| line.split("   ").next().unwrap())
        });
        for example in examples {
            // Arrange
            let line = example
                .replace("RANGE", "--start 9:1 --end 17:1")
                .replace("--gain-db DB", "--gain-db -1.5")
                .replace("DIR", "out")
                .replace("=DB", "=-1.5")
                .replace("=PAN", "=0.2")
                .replace(['[', ']'], "");

            // Act
            let request = parse(&args(&format!("riffra {line}")));

            // Assert
            assert!(request.is_ok(), "{example}: {}", request.unwrap_err());
        }
    }

    #[test]
    fn a_wrong_argument_reports_the_flags_of_its_command() {
        // Arrange
        let line = args("riffra render --host start capture --tracks riff --attach");

        // Act
        let error = parse(&line).unwrap_err().to_string();
        let group = parse(&args("riffra render mix")).unwrap_err().to_string();

        // Assert
        assert!(error.contains("--tracks"), "{error}");
        assert!(
            error.contains(
                "riffra render capture [--wait] [--all-tracks] [--track-id <TRACK_ID>[,...]]"
            ),
            "{error}"
        );
        assert!(!error.contains("--attach]"), "{error}");
        assert!(group.contains("|stems|remix|capture|"), "{group}");
    }

    #[test]
    fn a_group_lists_its_nested_commands_with_their_flags() {
        // Act
        let help = parse(&args("riffra device --help"))
            .unwrap_err()
            .to_string();

        // Assert
        assert!(
            help.contains(
                "parameter list <--track-id <TRACK_ID>|--bus-id <BUS_ID>|--master> \
                 --device-id <DEVICE_ID>\n"
            ),
            "{help}"
        );
    }
}
