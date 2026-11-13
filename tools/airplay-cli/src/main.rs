//! `airplay-cli`: find, inspect, test and play to AirPlay speakers without running Lar.
//!
//! F0 wrote the command-line definitions; card CL writes what each subcommand does.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use clap::{Args, Parser, Subcommand};
use lar_airplay::Repeat;

/// Find, inspect, test and play to AirPlay speakers.
#[derive(Debug, Parser)]
#[command(name = "airplay-cli", version, about)]
#[allow(dead_code)] // the fields are read by the bodies of card CL
struct Cli {
    /// Write every RTSP request and response of the run to this file (card CL decides the format).
    #[arg(long, global = true, value_name = "FILE")]
    capture: Option<PathBuf>,
    /// Log more; repeat for more.
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    verbose: u8,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// List the AirPlay speakers on the network.
    Discover(DiscoverArgs),
    /// Show a speaker's plain and encrypted /info and its decoded features.
    Info(InfoArgs),
    /// Check that Lar can connect to and pair with each speaker; --deep also plays 1 s of silence.
    Test(TestArgs),
    /// Play a test tone.
    Tone(ToneArgs),
    /// Play a WAV file.
    Play(PlayArgs),
}

#[derive(Debug, Args)]
#[allow(dead_code)] // the fields are read by the bodies of card CL
struct DiscoverArgs {
    /// How long to listen for answers.
    #[arg(long, default_value = "3s", value_parser = parse_duration)]
    timeout: Duration,
    /// Send the question here instead of the multicast group (for tests).
    #[arg(long, hide = true, value_name = "ADDR")]
    mdns_dest: Option<SocketAddr>,
}

#[derive(Debug, Args)]
#[allow(dead_code)] // the fields are read by the bodies of card CL
struct InfoArgs {
    /// A discovered name (any case) or host[:port].
    speaker: String,
}

#[derive(Debug, Args)]
#[allow(dead_code)] // the fields are read by the bodies of card CL
struct TestArgs {
    /// Discovered names (any case) or host[:port].
    #[arg(required = true)]
    speakers: Vec<String>,
    /// Also play 1 s of silence at volume 0.
    #[arg(long)]
    deep: bool,
}

#[derive(Debug, Args)]
#[allow(dead_code)] // the fields are read by the bodies of card CL
struct ToneArgs {
    /// Discovered names (any case) or host[:port].
    #[arg(required = true)]
    speakers: Vec<String>,
    /// The pitch.
    #[arg(long, default_value_t = 440)]
    hz: u32,
    /// How long it lasts.
    #[arg(long, default_value_t = 2)]
    seconds: u32,
    /// 0.0 to 1.0. The default is low so a test tone is never loud.
    #[arg(long, default_value_t = 0.2)]
    volume: f32,
}

#[derive(Debug, Args)]
#[allow(dead_code)] // the fields are read by the bodies of card CL
struct PlayArgs {
    /// Discovered names (any case) or host[:port].
    #[arg(required = true)]
    speakers: Vec<String>,
    /// The WAV file to play.
    #[arg(long, value_name = "FILE.wav")]
    file: PathBuf,
    /// 0.0 to 1.0; without it the speaker's volume stays as it is.
    #[arg(long)]
    volume: Option<f32>,
    /// once, a number of times, or forever.
    #[arg(long, default_value = "once", value_parser = parse_repeat)]
    repeat: Repeat,
    /// Stop after this long, for example 30s.
    #[arg(long, value_parser = parse_duration)]
    max_duration: Option<Duration>,
}

/// Parses `500ms`, `3s` or `2m`.
fn parse_duration(text: &str) -> Result<Duration, String> {
    let bad = || format!("{text:?} is not a duration; write for example 500ms, 3s or 2m");
    let (digits, unit): (&str, fn(u64) -> Duration) = if let Some(n) = text.strip_suffix("ms") {
        (n, Duration::from_millis)
    } else if let Some(n) = text.strip_suffix('s') {
        (n, Duration::from_secs)
    } else if let Some(n) = text.strip_suffix('m') {
        (n, |m| Duration::from_secs(m.saturating_mul(60)))
    } else {
        return Err(bad());
    };
    digits.parse().map(unit).map_err(|_| bad())
}

/// Parses `once`, `forever` or a count.
fn parse_repeat(text: &str) -> Result<Repeat, String> {
    match text.to_ascii_lowercase().as_str() {
        "once" => Ok(Repeat::Once),
        "forever" => Ok(Repeat::Forever),
        other => match other.parse::<u32>() {
            Ok(0) => Err("a repeat count must be at least 1".to_string()),
            Ok(1) => Ok(Repeat::Once),
            Ok(n) => Ok(Repeat::Times(n)),
            Err(_) => Err(format!("{text:?} is not once, forever or a number")),
        },
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Discover(_) => todo!("card CL"),
        Command::Info(_) => todo!("card CL"),
        Command::Test(_) => todo!("card CL"),
        Command::Tone(_) => todo!("card CL"),
        Command::Play(_) => todo!("card CL"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn help_lists_the_five_subcommands() {
        let help = Cli::command().render_help().to_string();
        for name in ["discover", "info", "test", "tone", "play"] {
            assert!(help.contains(name), "{name} missing from:\n{help}");
        }
        let names: Vec<_> = Cli::command()
            .get_subcommands()
            .map(|c| c.get_name().to_string())
            .collect();
        assert_eq!(names, ["discover", "info", "test", "tone", "play"]);
    }

    #[test]
    fn the_definitions_are_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn tone_defaults_are_quiet() {
        let cli = Cli::try_parse_from(["airplay-cli", "tone", "Kitchen"]).unwrap();
        let Command::Tone(tone) = cli.command else {
            panic!("not tone")
        };
        assert_eq!(tone.volume, 0.2);
        assert_eq!(tone.hz, 440);
        assert_eq!(tone.seconds, 2);
    }

    #[test]
    fn play_takes_many_speakers_and_options() {
        let cli = Cli::try_parse_from([
            "airplay-cli",
            "--capture",
            "c.txt",
            "play",
            "Kitchen",
            "10.0.0.5:7000",
            "--file",
            "a.wav",
            "--volume",
            "0.3",
            "--repeat",
            "3",
            "--max-duration",
            "30s",
            "-v",
        ])
        .unwrap();
        assert_eq!(cli.verbose, 1);
        assert_eq!(cli.capture, Some(PathBuf::from("c.txt")));
        let Command::Play(play) = cli.command else {
            panic!("not play")
        };
        assert_eq!(play.speakers, ["Kitchen", "10.0.0.5:7000"]);
        assert_eq!(play.repeat, Repeat::Times(3));
        assert_eq!(play.max_duration, Some(Duration::from_secs(30)));
        assert_eq!(play.volume, Some(0.3));
    }

    #[test]
    fn durations_and_repeats_parse() {
        assert_eq!(parse_duration("3s"), Ok(Duration::from_secs(3)));
        assert_eq!(parse_duration("500ms"), Ok(Duration::from_millis(500)));
        assert_eq!(parse_duration("2m"), Ok(Duration::from_secs(120)));
        assert!(parse_duration("3").is_err());
        assert_eq!(parse_repeat("once"), Ok(Repeat::Once));
        assert_eq!(parse_repeat("Forever"), Ok(Repeat::Forever));
        assert_eq!(parse_repeat("1"), Ok(Repeat::Once));
        assert!(parse_repeat("0").is_err());
        assert!(parse_repeat("often").is_err());
    }

    #[test]
    fn a_speaker_is_required() {
        assert!(Cli::try_parse_from(["airplay-cli", "play", "--file", "a.wav"]).is_err());
        assert!(Cli::try_parse_from(["airplay-cli", "info"]).is_err());
    }
}
