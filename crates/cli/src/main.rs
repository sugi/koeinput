mod dict_cmd;
mod listen;
mod model_cmd;
mod term_cmd;
mod transcribe;

use clap::{CommandFactory, Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "koeinput", version, about = "Japanese voice input (KoeInput)")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Dictate through the daemon: Enter starts, Enter stops, Ctrl-C cancels.
    Listen,
    /// Show the daemon's status.
    Status,
    /// Transcribe WAV files in-process, without the daemon.
    Transcribe {
        /// Also print partial results while transcribing.
        #[arg(long)]
        partials: bool,
        /// Feed the audio at the speed it was recorded, as the daemon receives it.
        #[arg(long)]
        realtime: bool,
        /// WAV files to transcribe.
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
    /// Manage recognition models.
    Model {
        #[command(subcommand)]
        cmd: ModelCmd,
    },
    /// Edit the user dictionary.
    Dict {
        #[command(subcommand)]
        cmd: DictCmd,
    },
    /// Edit the technical terms that are matched by their reading.
    Term {
        #[command(subcommand)]
        cmd: TermCmd,
    },
    /// Print the man page in roff format.
    #[command(hide = true)]
    Manpage,
}

#[derive(Subcommand)]
enum DictCmd {
    /// Add an entry, or replace the entry for the same wrong form.
    Add {
        /// Text as the recognizer writes it.
        wrong: String,
        /// Text to put in its place.
        right: String,
    },
    /// Remove the entry for a wrong form.
    Remove {
        /// Wrong form of the entry.
        wrong: String,
    },
    /// Print every entry as wrong<TAB>right.
    List,
}

#[derive(Subcommand)]
enum TermCmd {
    /// Add a term, or replace your entry for the same term.
    Add {
        /// Term as it should be written.
        term: String,
        /// How the term sounds, in kana.
        #[arg(required = true)]
        readings: Vec<String>,
        /// Words, separated by commas, one of which must be in the same text.
        #[arg(long)]
        context: Vec<String>,
    },
    /// Remove your entry for a term; a built-in term of that name works again.
    Remove {
        /// Term to remove.
        term: String,
    },
    /// Turn a built-in term off.
    Disable {
        /// Term to turn off.
        term: String,
    },
    /// Print your terms as term<TAB>readings<TAB>context.
    List {
        /// Print every term in effect, with the built-in ones.
        #[arg(long)]
        all: bool,
    },
}

#[derive(Subcommand)]
enum ModelCmd {
    /// List the catalog and which models are installed.
    List,
    /// Download and install a model.
    Install {
        /// Model id from the catalog.
        id: String,
        /// Install from files you already downloaded: the archive or file, or the directory
        /// that holds the files of a model made of several files.
        #[arg(long, value_name = "PATH")]
        from_file: Option<PathBuf>,
    },
    /// Remove an installed model.
    Remove {
        /// Model id.
        id: String,
    },
    /// Make an installed model the default, or with --final the final-stage model.
    Use {
        /// Model id; with --final, `none` turns the final-stage model off.
        id: String,
        /// Set the model that decodes the final text; partial text keeps using the default model.
        #[arg(long = "final")]
        final_stage: bool,
    },
}

fn main() -> std::process::ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        .init();
    let cli = Cli::parse();
    let paths = koeinput_core::config::Paths::from_env();
    let result = match cli.cmd {
        Cmd::Listen => listen::run(),
        Cmd::Status => listen::status(&paths),
        Cmd::Transcribe {
            partials,
            realtime,
            files,
        } => transcribe::run(&paths, transcribe::Options { partials, realtime }, &files),
        Cmd::Dict { cmd } => match cmd {
            DictCmd::Add { wrong, right } => dict_cmd::add(&paths, &wrong, &right),
            DictCmd::Remove { wrong } => dict_cmd::remove(&paths, &wrong),
            DictCmd::List => dict_cmd::list(&paths),
        },
        Cmd::Term { cmd } => match cmd {
            TermCmd::Add {
                term,
                readings,
                context,
            } => term_cmd::add(&paths, &term, &readings, &context),
            TermCmd::Remove { term } => term_cmd::remove(&paths, &term),
            TermCmd::Disable { term } => term_cmd::disable(&paths, &term),
            TermCmd::List { all } => term_cmd::list(&paths, all),
        },
        Cmd::Manpage => manpage().map_err(Into::into),
        Cmd::Model { cmd } => match cmd {
            ModelCmd::List => model_cmd::list(&paths),
            ModelCmd::Install { id, from_file } => {
                model_cmd::install(&paths, &id, from_file.as_deref())
            }
            ModelCmd::Remove { id } => model_cmd::remove(&paths, &id),
            ModelCmd::Use { id, final_stage } => {
                if final_stage {
                    model_cmd::use_final(&paths, &id)
                } else {
                    model_cmd::use_model(&paths, &id)
                }
            }
        },
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("koeinput: {e:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

const COMMANDS_ROFF: &str = r#".SH COMMANDS
.TP
\fBlisten\fR
Dictate through the daemon: Enter starts, Enter stops, Ctrl\-C cancels.
.TP
\fBstatus\fR
Show the daemon's status.
.TP
\fBtranscribe\fR [\fB\-\-partials\fR] [\fB\-\-realtime\fR] \fIFILE\fR...
Transcribe WAV files in\-process, without the daemon. \fB\-\-partials\fR also prints partial results. \fB\-\-realtime\fR feeds the audio at the speed it was recorded, so the times match a dictation; without it, the audio is fed as fast as it is decoded.
.TP
\fBmodel list\fR
List the catalog and which models are installed.
.TP
\fBmodel install\fR \fIID\fR [\fB\-\-from\-file\fR \fIPATH\fR]
Download and install a model. With \fB\-\-from\-file\fR, install from files you already downloaded instead. \fIPATH\fR is the downloaded archive or file. For a model made of several files, such as cohere\-transcribe\-2, it is the directory that holds them. The files are copied and checked against the catalog.
.TP
\fBmodel remove\fR \fIID\fR
Remove an installed model.
.TP
\fBmodel use\fR \fIID\fR
Make an installed model the default.
.TP
\fBmodel use\fR \fIID\fR \fB\-\-final\fR
Use a second model for the final text, while the default model keeps producing the partial text. \fBmodel use \-\-final none\fR turns it off.
.TP
\fBdict add\fR \fIWRONG\fR \fIRIGHT\fR
Add a dictionary entry, or replace the entry for the same \fIWRONG\fR. The daemon picks it up at the next session. Both forms must be non\-empty, so an entry that deletes a word is made by editing the file by hand.
.TP
\fBdict remove\fR \fIWRONG\fR
Remove every entry for \fIWRONG\fR.
.TP
\fBdict list\fR
Print the dictionary entries as \fIWRONG\fR, a tab, and \fIRIGHT\fR.
.TP
\fBterm add\fR \fITERM\fR \fIREADING\fR... [\fB\-\-context\fR \fIWORDS\fR]
Add a term that is matched by how it sounds, or replace your entry for the same \fITERM\fR. With \fB\-\-context\fR, the term is written only when one of the comma\-separated \fIWORDS\fR is in the same text; use it when \fIREADING\fR is also an ordinary word.
.TP
\fBterm remove\fR \fITERM\fR
Remove your entry for \fITERM\fR. A built\-in term that the entry replaced or turned off works again.
.TP
\fBterm disable\fR \fITERM\fR
Turn a built\-in term off.
.TP
\fBterm list\fR [\fB\-\-all\fR]
Print your terms in the format of the term file. \fB\-\-all\fR prints every term in effect, with the built\-in ones.
.SH DICTIONARY FILE
The dictionary is a UTF\-8 text file with one entry per line: the text as the recognizer writes it (\fIWRONG\fR), a tab, and the text to put in its place (\fIRIGHT\fR). Empty lines and lines starting with # are ignored. A line without a tab is skipped with a warning. When \fIRIGHT\fR is empty, the word is deleted from the result; this can only be written by hand. The longest match wins. \fBdict add\fR and \fBdict remove\fR keep comments and the order of lines. The daemon reads the file again at the next session after it changed; a file larger than 1 MiB is not reloaded.
.SH TERM FILE
Terms are matched by how they sound. KoeInput comes with a list of technical terms, and your own file adds to it. Both are UTF\-8 text files with one entry per line: the term as it should be written, a tab, its readings in kana separated by commas, and optionally another tab and context words separated by commas. Empty lines and lines starting with # are ignored.
.PP
Matching ignores hiragana and katakana, long vowel marks, width, case, spaces and middle dots, and common spelling variants. A reading does not match inside a longer word. In a run of katakana, a term may stand next to words that KoeInput knows, such as the names of the group \fB@compound\fR. Spaces in a reading split it into the words of the term, so that text with some of the words in Latin letters matches too.
.PP
When an entry has context words, one of them must be in the same text. A term without context words of its own counts there in any of its readings. A name that starts with @ stands for a group, which a line with that name, a tab and its words defines or adds to. \fB@number\fR stands for a number right before the reading.
.PP
The dictionary runs first, and terms do not change what it wrote. Your entry for a term replaces the built\-in entries for it, and an entry with nothing after the tab turns them off. When two terms have the same reading, yours wins. The daemon reads the files again as it does the dictionary. \fBbuiltin_terms = false\fR in \fIconfig.toml\fR turns the built\-in list off.
.SH NOTES
Recognition runs locally; no audio leaves the machine. The daemon is started on demand through D\-Bus.
.SH FILES
.TP
\fI~/.config/koeinput/config.toml\fR
Settings, including the selected model.
.TP
\fI~/.config/koeinput/dictionary.tsv\fR
User dictionary.
.TP
\fI~/.config/koeinput/terms.tsv\fR
User terms.
.TP
\fI~/.local/share/koeinput/models/\fR
Installed models.
.TP
\fI/usr/share/koeinput/models.toml\fR
Model catalog.
.TP
\fI/usr/share/koeinput/terms.tsv\fR
Built\-in terms.
"#;

/// The package ships this one page only, so it describes every subcommand itself.
fn manpage() -> std::io::Result<()> {
    use std::io::Write;
    let cmd = Cli::command().disable_help_subcommand(true);
    let man = clap_mangen::Man::new(cmd).date("2026-12");
    let mut out = std::io::stdout().lock();
    man.render_title(&mut out)?;
    man.render_name_section(&mut out)?;
    man.render_synopsis_section(&mut out)?;
    man.render_description_section(&mut out)?;
    man.render_options_section(&mut out)?;
    out.write_all(COMMANDS_ROFF.as_bytes())?;
    man.render_version_section(&mut out)?;
    Ok(())
}
