//! `ob` — the Orbita command line. All logic lives in the `orbita` library.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result};

#[cfg(feature = "mimalloc")]
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

use orbita::cli::{AgentCommands, CacheCommands, Cli, Commands, SelfCommands};
use orbita::commands::{
    build, cache, config, db, deps, doctor, exec, generate, init, queue, resource, routes, tasks,
    toolchain,
};
use orbita::runtime::OrbRuntime;
use orbita::{bundler, docs_cli, error_fmt, fmt_lint, lsp, repl, tailwind};

/// Set once the command is surrounded by blank lines, so an error does not add a second one.
static PADDED: AtomicBool = AtomicBool::new(false);

/// True for the message Rust's `println!` panics with when the reader of a pipe went away
/// (`ob db status | head`): that is not a fault, so the command ends quietly like any Unix tool.
fn is_broken_pipe(message: &str) -> bool {
    message.contains("Broken pipe")
        || message.contains("os error 32")
        || message.contains("os error 232")
}

/// Exit quietly, with the status a process killed by SIGPIPE has (128 + 13), when stdout is closed.
fn exit_quietly_on_closed_stdout() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info.payload();
        let message = payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| payload.downcast_ref::<&str>().copied())
            .unwrap_or("");
        if is_broken_pipe(message) {
            std::process::exit(141);
        }
        // The last 50 ms of access lines are not lost to a panic (SIGKILL cannot be caught, and loses them).
        orbita::runtime::observability::flush_access_log_nowait();
        default(info);
    }));
}

/// The command runs on a thread with a roomy stack: the main thread of Windows has 1 MiB, and the
/// future that dispatches every command (large in a debug build) does not fit in it.
fn main() -> ExitCode {
    let work = std::thread::Builder::new()
        .name("ob-main".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .map(|rt| rt.block_on(async_main()))
        })
        .expect("failed to start the main thread");
    match work.join() {
        Ok(Ok(code)) => code,
        Ok(Err(e)) => {
            eprintln!("failed to start the async runtime: {e}");
            ExitCode::from(1)
        }
        Err(_) => ExitCode::from(101),
    }
}

async fn async_main() -> ExitCode {
    exit_quietly_on_closed_stdout();
    let started = std::time::Instant::now();
    let args: Vec<String> = std::env::args().collect();
    let project = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let agent = orbita::agent_mode::init(&project);
    let code = run_and_report().await;
    if agent {
        let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        orbita::agent_mode::record(&project, &args, exit_number(code), ms);
    }
    code
}

/// The number inside an `ExitCode` (it has no accessor): the last run of digits of its debug text.
fn exit_number(code: ExitCode) -> i32 {
    let text = format!("{code:?}");
    let digits: String = text
        .chars()
        .rev()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(char::is_ascii_digit)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    digits.parse().unwrap_or(1)
}

async fn run_and_report() -> ExitCode {
    match run().await {
        Ok(code) => code,
        Err(err) => {
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let text = error_fmt::format_terminal_error(&format!("{err:#}"), &cwd, None);
            if PADDED.load(Ordering::Relaxed) {
                // The blank line before is already printed; add the one after.
                let body = text.trim_start_matches('\n');
                eprint!("{body}");
                if !body.ends_with("\n\n") {
                    eprintln!();
                }
            } else {
                eprint!("{text}");
            }
            ExitCode::from(1)
        }
    }
}

/// On a terminal, human-readable output sits between two blank lines. Piped output is left alone
/// (scripts and tests read it as is), and so are the JSON modes and the language server.
fn wants_padding(command: &Commands) -> bool {
    padding_for(std::io::stdout().is_terminal(), command)
}

fn padding_for(is_terminal: bool, command: &Commands) -> bool {
    if !is_terminal {
        return false;
    }
    if matches!(
        command,
        Commands::Run {
            target: Some(t),
            no_tui: false,
            ..
        } if t == "dev"
    ) {
        return false;
    }
    !matches!(
        command,
        Commands::Lsp
            | Commands::Doctor { json: true, .. }
            | Commands::Routes { json: true, .. }
            | Commands::Tasks { json: true }
            | Commands::Completions { .. }
    )
}

async fn run() -> Result<ExitCode> {
    let cwd = std::env::current_dir().context("failed to determine current working directory")?;

    if orbita::agent_mode::active() {
        let args: Vec<String> = std::env::args().collect();
        orbita::agent_mode::refuse_allow_flags(&args)?;
    }

    // A binary produced by `ob build --compile` runs its embedded app directly.
    if let Some(bundle) = bundler::try_load_embedded_bundle()? {
        let script_args: Vec<String> = std::env::args().skip(1).collect();
        let rt = OrbRuntime::new(
            cwd,
            bundle.meta.permissions,
            Some(bundle.files),
            script_args,
        )?;
        rt.run_embedded_entry(&bundle.meta.entry).await?;
        return Ok(ExitCode::SUCCESS);
    }

    orbita::style::enable_ansi();
    // `--color` applies to the parser's own output too, so it is read before parsing.
    let raw_args: Vec<String> = std::env::args().collect();
    if let Some(c) = orbita::style::choice_from_args(&raw_args) {
        orbita::style::set_choice(c);
    }
    let clap_color = match orbita::style::choice() {
        orbita::style::ColorChoice::Always => clap::ColorChoice::Always,
        orbita::style::ColorChoice::Never => clap::ColorChoice::Never,
        orbita::style::ColorChoice::Auto => clap::ColorChoice::Auto,
    };
    let parsed = {
        use clap::{CommandFactory, FromArgMatches};
        Cli::command()
            .color(clap_color)
            .try_get_matches_from(&raw_args)
            .and_then(|m| Cli::from_arg_matches(&m))
    };
    let command = match parsed {
        Ok(cli) => cli.command,
        // `--help`, `--version` and usage errors are commands too: same blank lines around them.
        Err(e) => {
            if e.kind() == clap::error::ErrorKind::DisplayVersion {
                orbita::toolchain::dispatch_if_needed(&cwd, true)?;
            }
            let tty = if e.use_stderr() {
                std::io::stderr().is_terminal()
            } else {
                std::io::stdout().is_terminal()
            };
            if tty {
                println!();
            }
            let _ = e.print();
            if tty {
                println!();
            }
            return Ok(ExitCode::from(u8::try_from(e.exit_code()).unwrap_or(2)));
        }
    };
    // A project that pins an Orbita version runs on that version. `install` and `self` are what
    // fix a mismatch, so they never hand over; `doctor` reports a missing version instead of
    // refusing.
    if !matches!(
        command,
        Commands::Install { .. }
            | Commands::SelfCmd { .. }
            | Commands::Upgrade { .. }
            | Commands::Completions { .. }
    ) {
        orbita::toolchain::dispatch_if_needed(&cwd, matches!(command, Commands::Doctor { .. }))?;
    }

    let padded = wants_padding(&command);
    if padded {
        println!();
        PADDED.store(true, Ordering::Relaxed);
    }
    let result = execute(&cwd, command).await;
    if padded && result.is_ok() {
        println!();
    }
    result
}

async fn execute(cwd: &Path, command: Commands) -> Result<ExitCode> {
    let cwd = cwd.to_path_buf();
    // Commands that start the application refuse a configuration that would silently fall back
    // to defaults. `doctor` and `config show` report instead of refusing.
    if matches!(
        command,
        Commands::Run { .. }
            | Commands::Test { .. }
            | Commands::Db { .. }
            | Commands::Routes { .. }
            | Commands::Worker { .. }
            | Commands::Queue { .. }
            | Commands::Console { .. }
            | Commands::Cmd { .. }
    ) {
        orbita::config_check::enforce(&cwd)?;
    }

    match command {
        Commands::Init {
            name,
            web,
            api,
            cli,
            agent,
            no_agent,
            agent_init,
        } => init::init(&cwd, name, web, api, cli, agent, no_agent, agent_init)?,
        Commands::Generate { kind } => generate::generate(&cwd, kind)?,
        Commands::Resource { command } => resource::resource(&cwd, command)?,
        Commands::Db { command } => db::db(&cwd, command).await?,
        Commands::Add { spec } => deps::cmd_add(&cwd, &spec).await?,
        Commands::Remove { alias } => deps::cmd_remove(&cwd, &alias)?,
        Commands::Sync => deps::cmd_sync(&cwd).await?,
        Commands::Tree { json } => deps::tree(&cwd, json).await?,
        Commands::Run {
            target,
            watch,
            no_tui,
            perms,
            args,
        } => {
            return exec::run_target(&cwd, target, watch, no_tui, perms, args).await;
        }
        Commands::Config { command } => config::config(&cwd, command)?,
        Commands::Completions { shell } => {
            use clap::CommandFactory;
            print!("{}", orbita::completions::script(shell, &Cli::command()));
        }
        Commands::Tasks { json } => tasks::tasks(&cwd, json)?,
        Commands::Doctor { json, strict } => return doctor::doctor(&cwd, json, strict).await,
        Commands::Routes { file, json, perms } => routes::routes(&cwd, file, json, perms).await?,
        Commands::Worker {
            file,
            queue: queues,
            concurrency,
            max_jobs,
            max_time,
            sleep,
            stop_when_empty,
            grace,
            perms,
        } => {
            queue::worker(
                &cwd,
                file,
                queue::WorkerArgs {
                    queues,
                    concurrency,
                    max_jobs,
                    max_time,
                    sleep,
                    stop_when_empty,
                    grace,
                },
                perms,
            )
            .await?
        }
        Commands::Queue { args, perms } => queue::command(&cwd, args, perms)?,
        Commands::Eval { code, perms } => exec::eval(&cwd, code, perms).await?,
        Commands::Test {
            path,
            database,
            reset,
            filter,
            no_migrate,
            watch,
            coverage,
            lcov,
            json,
            perms,
        } => {
            return exec::test(
                &cwd,
                exec::TestCommand {
                    path,
                    database,
                    reset,
                    filter,
                    no_migrate,
                    watch,
                    coverage,
                    lcov,
                    json,
                    perms,
                },
            )
            .await;
        }
        Commands::Repl { perms } => repl::run_repl(&cwd, perms.resolve_with_manifest(&cwd)).await?,
        Commands::Console { perms } => exec::console(&cwd, perms).await?,
        Commands::Cmd { name, perms, args } => exec::custom(&cwd, name, perms, args).await?,
        Commands::Build {
            entry,
            compile,
            target,
            output,
            embed,
            perms,
        } => build::cmd_build(&cwd, &entry, compile, target, output, &embed, perms)?,
        Commands::Install { version, yes } => toolchain::install(&cwd, version, yes).await?,
        Commands::Upgrade { to, check, yes } => {
            orbita::toolchain::upgrade::upgrade(&cwd, to, check, yes).await?
        }
        Commands::SelfCmd { command } => match command {
            SelfCommands::List { json } => toolchain::list(&cwd, json)?,
            SelfCommands::Lock => toolchain::lock(&cwd)?,
            SelfCommands::Prune { dry_run, keep, yes } => {
                orbita::toolchain::prune::prune(dry_run, keep, yes)?
            }
        },
        Commands::Agent { command } => match command {
            AgentCommands::Ignore => orbita::agent_ignore::run(&cwd)?,
            AgentCommands::Skills { update, yes } => orbita::agent_skills::run(&cwd, update, yes)?,
            AgentCommands::Log { json } => orbita::agent_mode::show_log(&cwd, json)?,
        },
        Commands::Cache { command } => match command {
            CacheCommands::Clean { dry_run } => cache::cmd_cache_clean(dry_run)?,
        },
        Commands::Fmt { check, paths } => fmt_lint::run_fmt(&paths, check)?,
        Commands::Lint { paths, json } => fmt_lint::run_lint(&paths, json)?,
        Commands::Lsp => lsp::run_lsp_stdio()?,
        Commands::Docs { topic } => docs_cli::print_docs(topic.as_deref())?,
        Commands::Search { query } => docs_cli::search_docs(&query)?,
        Commands::Tailwind { args } => {
            let code = tailwind::run_tailwind(&args).await?;
            if code != 0 {
                return Ok(ExitCode::from(code as u8));
            }
        }
    }

    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_gets_blank_lines_around_the_output_and_a_pipe_does_not() {
        let tasks = Commands::Tasks { json: false };
        assert!(padding_for(true, &tasks));
        assert!(!padding_for(false, &tasks));
    }

    #[test]
    fn json_output_and_the_language_server_are_left_alone() {
        assert!(!padding_for(true, &Commands::Tasks { json: true }));
        assert!(!padding_for(
            true,
            &Commands::Doctor {
                json: true,
                strict: false
            }
        ));
        assert!(!padding_for(true, &Commands::Lsp));
        assert!(padding_for(
            true,
            &Commands::Doctor {
                json: false,
                strict: false
            }
        ));
    }

    #[test]
    fn a_closed_stdout_is_recognised_and_other_panics_are_not() {
        assert!(super::is_broken_pipe(
            "failed printing to stdout: Broken pipe (os error 32)"
        ));
        assert!(!super::is_broken_pipe("index out of bounds"));
    }
}
