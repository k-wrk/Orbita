use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::permissions::Permissions;

/// ob (Orbita) — All-in-one runtime, package manager, and compiler for Lua, TypeLua (.tyl), and Luax (.luax)
#[derive(Debug, Parser)]
#[command(name = "ob", version, about, long_about = None, styles = crate::style::CLAP_STYLES, after_help = TOP_EXAMPLES)]
pub struct Cli {
    /// When to use colors in the output (`NO_COLOR` and `FORCE_COLOR` are honoured under `auto`)
    #[arg(
        long,
        global = true,
        value_enum,
        default_value = "auto",
        value_name = "WHEN"
    )]
    pub color: crate::style::ColorChoice,

    #[command(subcommand)]
    pub command: Commands,
}

const TOP_EXAMPLES: &str = "\
Examples:
  ob init --web            Start a web project
  ob run src/main.tyl      Run it
  ob test                  Run the tests
  ob doctor                Check the environment
  ob generate model post   Scaffold a model

Run `ob <command> --help` for the options of one command.";

/// Capability permission flags (`--allow-*` and `-A`).
#[derive(Debug, Clone, Default, Args)]
pub struct PermissionFlags {
    /// Grant all permissions (read, write, net, env, run)
    #[arg(short = 'A', long = "allow-all")]
    pub allow_all: bool,

    /// Allow filesystem read access (optionally scoped with `--allow-read=dir1,dir2`)
    #[arg(
        long = "allow-read",
        value_name = "PATHS",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = ""
    )]
    pub allow_read: Option<String>,

    /// Allow filesystem write access (optionally scoped with `--allow-write=dir1,dir2`)
    #[arg(
        long = "allow-write",
        value_name = "PATHS",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = ""
    )]
    pub allow_write: Option<String>,

    /// Allow network access (optionally scoped with `--allow-net=host1,host2`)
    #[arg(
        long = "allow-net",
        value_name = "HOSTS",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = ""
    )]
    pub allow_net: Option<String>,

    /// Allow reading environment variables (optionally scoped with `--allow-env=VAR1,VAR2`)
    #[arg(
        long = "allow-env",
        value_name = "VARS",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = ""
    )]
    pub allow_env: Option<String>,

    /// Allow running subprocesses (optionally scoped with `--allow-run=cmd1,cmd2`)
    #[arg(
        long = "allow-run",
        value_name = "CMDS",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = ""
    )]
    pub allow_run: Option<String>,
}

impl PermissionFlags {
    pub fn has_explicit_flags(&self) -> bool {
        self.allow_all
            || self.allow_read.is_some()
            || self.allow_write.is_some()
            || self.allow_net.is_some()
            || self.allow_env.is_some()
            || self.allow_run.is_some()
    }

    pub fn to_permissions(&self) -> Permissions {
        let wrap = |opt: &Option<String>| -> Option<Option<String>> {
            opt.as_ref()
                .map(|s| if s.is_empty() { None } else { Some(s.clone()) })
        };
        Permissions::from_flags(
            self.allow_all,
            wrap(&self.allow_read),
            wrap(&self.allow_write),
            wrap(&self.allow_net),
            wrap(&self.allow_env),
            wrap(&self.allow_run),
        )
    }

    /// Resolves effective permissions: explicit CLI flags override `ob.toml` `[permissions]`.
    pub fn resolve_with_manifest(&self, project_dir: &std::path::Path) -> Permissions {
        if crate::agent_mode::active() {
            return crate::agent_mode::permissions(project_dir);
        }
        if self.has_explicit_flags() {
            return self.to_permissions();
        }
        if let Ok(manifest) = crate::manifest::Manifest::load(project_dir)
            && let Some(ref pcfg) = manifest.permissions
        {
            return pcfg.to_permissions_for(project_dir);
        }
        self.to_permissions()
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum BuildTarget {
    /// Transpile .luax/.tylx to Luau (or build a single-file binary with --compile)
    Luau,
    /// Compile Lua / TypeLua / Luax to modern JavaScript (Gleam-style)
    Js,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Initialize a new Orbita project (ob.toml + src/main.tyl, --web, --api, or --cli)
    #[command(
        after_help = "Examples:\n  ob init --web        A web app with pages and live reload\n  ob init --api        A JSON API\n  ob init --cli        A command-line tool"
    )]
    Init {
        /// Project name (defaults to the current directory name)
        name: Option<String>,

        /// Scaffold a fullstack web project (ob:router + .tyl/.html/.css apps)
        #[arg(long, conflicts_with_all = ["api", "cli"])]
        web: bool,

        /// Scaffold a JSON REST API project (ob:router + CORS + JWT auth + ob:db, no HTML/public)
        #[arg(long, conflicts_with_all = ["web", "cli"])]
        api: bool,

        /// Scaffold a standalone terminal CLI tool (ob:cli + single-file binary build)
        #[arg(long, conflicts_with_all = ["web", "api"])]
        cli: bool,

        /// Write AGENTS.md, a guide for AI coding agents (Claude Code, Cursor, Codex, Antigravity).
        /// A new project gets it without this flag; alone, in an existing project, it writes just that file
        #[arg(long, conflicts_with = "no_agent")]
        agent: bool,

        /// Do not write AGENTS.md in a new project
        #[arg(long = "no-agent")]
        no_agent: bool,

        /// Old name of `--agent`
        #[arg(long = "agent-init", hide = true, conflicts_with = "no_agent")]
        agent_init: bool,
    },

    /// Generate apps, routes, components, models, resources, auth, migrations, locales, or commands
    #[command(alias = "g")]
    #[command(
        after_help = "Examples:\n  ob generate model Post title:string body:text\n  ob generate route /about\n  ob generate app blog"
    )]
    Generate {
        #[command(subcommand)]
        kind: GenerateKind,
    },

    /// Keep generated code in step with resources/<name>.toml: `diff` shows the changes, `apply` writes them
    #[command(
        after_help = "Examples:\n  ob resource diff      What would change, without writing\n  ob resource apply     Write the models, routes, migration and tests"
    )]
    Resource {
        #[command(subcommand)]
        command: ResourceCommand,
    },

    /// Add a dependency to ob.toml and sync the project
    #[command(after_help = "Examples:\n  ob add owner/repo\n  ob add owner/repo@v1.2.0")]
    Add {
        /// Package spec in `owner/repo@version` or `alias=owner/repo@version` format
        spec: String,
    },

    /// Remove a dependency from ob.toml, ob.lock, and .ob/packages/
    Remove {
        /// Dependency alias to remove
        alias: String,
    },

    /// Sync dependencies according to ob.toml and ob.lock
    Sync,

    /// Print a completion script for a shell (bash, zsh, fish, powershell)
    #[command(
        after_help = "Examples:\n  ob completions zsh > ~/.zfunc/_ob      Install for zsh\n  eval \"$(ob completions bash)\"          Try it in the current bash session\n  ob completions fish | source           Try it in the current fish session"
    )]
    Completions {
        /// The shell to generate the script for
        #[arg(value_enum)]
        shell: crate::completions::Shell,
    },

    /// List the scripts of [scripts] in ob.toml, the ones `ob run <name>` runs
    Tasks {
        /// Machine-readable JSON output
        #[arg(long)]
        json: bool,
    },

    /// Check that the project environment is sane (config, secrets, database, migrations, lockfile)
    #[command(
        after_help = "Examples:\n  ob doctor             Check the project\n  ob doctor --json      The same, for a script or an agent"
    )]
    Doctor {
        /// Machine-readable JSON output
        #[arg(long)]
        json: bool,

        /// Treat warnings as failures (exit 1)
        #[arg(long)]
        strict: bool,
    },

    /// Inspect the configuration the application will actually use
    Config {
        #[command(subcommand)]
        command: ConfigCommands,
    },

    /// Print the routing table (method, path, kind, source). Runs the entry point without serving.
    #[command(after_help = "Examples:\n  ob routes\n  ob routes --json")]
    Routes {
        /// Entry file to run (default: src/main.tyl, src/main.lua or src/server.tyl)
        file: Option<PathBuf>,

        /// Machine-readable JSON output
        #[arg(long)]
        json: bool,

        #[command(flatten)]
        perms: PermissionFlags,
    },

    /// Run the queue worker: load the job definitions, then run jobs until stopped (SIGTERM drains)
    Worker {
        /// File that defines the jobs (default: src/worker.tyl, src/worker.lua, worker.tyl, worker.lua)
        file: Option<PathBuf>,

        /// Queues to serve, in priority order, separated by commas
        #[arg(long, default_value = "default")]
        queue: String,

        /// Jobs to run at the same time (they overlap while they wait on I/O)
        #[arg(long, default_value_t = 1)]
        concurrency: usize,

        /// Stop after this many jobs
        #[arg(long)]
        max_jobs: Option<usize>,

        /// Stop after this many seconds
        #[arg(long)]
        max_time: Option<u64>,

        /// Seconds to wait between polls when nothing is ready
        #[arg(long, default_value_t = 1)]
        sleep: u64,

        /// Exit when no job is ready instead of waiting for more
        #[arg(long)]
        stop_when_empty: bool,

        /// Seconds the running jobs get after SIGTERM before the worker gives up on them
        #[arg(long, default_value_t = 30)]
        grace: u64,

        #[command(flatten)]
        perms: PermissionFlags,
    },

    /// Inspect and operate the queue: stats, failed, retry, forget, flush, prune, pause, resume
    Queue {
        /// stats [queue] | check-driver | failed | retry <id|all> | forget <id> | flush | prune | pause [queue] | resume [queue]
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,

        #[command(flatten)]
        perms: PermissionFlags,
    },

    /// Run a file (.tyl/.lua), a script from [scripts] in ob.toml, or a custom command in src/commands/ (omit target to list all)
    #[command(
        after_help = "Examples:\n  ob run                          List scripts in ob.toml and commands in src/commands/\n  ob run src/main.tyl             Run a file\n  ob run --watch src/main.tyl     Restart on every change\n  ob run dev                      A script from [scripts] in ob.toml\n  ob run sync --dry-run           A custom command in src/commands/"
    )]
    Run {
        /// File path, script name from [scripts], or custom command from src/commands/ (omit to list)
        target: Option<String>,

        /// Automatically restart when project files change
        #[arg(long)]
        watch: bool,

        /// For `ob run dev` on a terminal: print the output as it comes instead of opening the panel
        #[arg(long = "no-tui")]
        no_tui: bool,

        #[command(flatten)]
        perms: PermissionFlags,

        /// Extra flags and arguments passed through to the script or command
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },

    /// Evaluate a Lua/TypeLua snippet directly
    Eval {
        /// Lua/TypeLua code to execute
        code: String,

        #[command(flatten)]
        perms: PermissionFlags,
    },

    /// Run the test suite (*_test.lua, *_test.tyl, *.test.lua, *.test.tyl)
    #[command(
        after_help = "Examples:\n  ob test\n  ob test --coverage\n  ob test src/models/post_test.tyl"
    )]
    Test {
        /// Specific test file or directory (optional)
        path: Option<PathBuf>,

        /// Run against this database instead of the configured one: a SQLite path,
        /// `postgres://...` or `mysql://...`. Overrides `DATABASE_URL` and `config.toml`.
        #[arg(long, value_name = "URL")]
        database: Option<String>,

        /// Before each test file, drop every table in the `--database` target and re-apply the
        /// migrations. Needs `--database` naming a test database (its name contains `test`), and
        /// refuses to run when `APP_ENV` is production.
        #[arg(long, requires = "database")]
        reset: bool,

        /// Run only the tests whose name contains this text, or every test of a file whose path
        /// contains it (case-insensitive).
        #[arg(long, value_name = "TEXT")]
        filter: Option<String>,

        /// Skip applying `migrations/` automatically before running tests.
        #[arg(long)]
        no_migrate: bool,

        /// Re-run tests automatically when source or test files change.
        #[arg(short = 'w', long)]
        watch: bool,

        /// Print per-file line coverage for `.tyl`/`.lua` files executed by the test suite.
        #[arg(long)]
        coverage: bool,

        /// Write an LCOV coverage report to this file (implies `--coverage`).
        #[arg(long, value_name = "FILE")]
        lcov: Option<PathBuf>,

        /// Machine-readable JSON output: `{ ok, passed, failed, skipped, files, items: [...], summary }`
        #[arg(long, conflicts_with = "watch")]
        json: bool,

        #[command(flatten)]
        perms: PermissionFlags,
    },

    /// Start the interactive Luau / TypeLua REPL
    Repl {
        #[command(flatten)]
        perms: PermissionFlags,
    },

    /// Start a project-aware interactive console with `db`, `config`, and `cache` preloaded (alias: tinker)
    #[command(visible_alias = "tinker")]
    Console {
        #[command(flatten)]
        perms: PermissionFlags,
    },

    /// Compile to a single-file executable (--compile) or to JavaScript (--target js)
    #[command(
        after_help = "Examples:\n  ob build src/main.tyl --compile -o dist/app     One self-contained binary\n  ob build src/main.tyl --target js               JavaScript instead of a binary"
    )]
    Build {
        /// Entry file (.lua, .tyl, .luax, .tylx)
        entry: PathBuf,

        /// Produce a standalone single-file executable with runtime + code + embedded assets
        #[arg(long)]
        compile: bool,

        /// Compilation target (`luau` or `js`)
        #[arg(long, value_enum, default_value_t = BuildTarget::Luau)]
        target: BuildTarget,

        /// Output file path
        #[arg(short = 'o', long = "output")]
        output: Option<PathBuf>,

        /// Extra glob patterns for files to embed in the executable (e.g. --embed "public/**")
        #[arg(long = "embed")]
        embed: Vec<String>,

        #[command(flatten)]
        perms: PermissionFlags,
    },

    /// Display the dependency tree, sync status, and SHA-256 hashes
    Tree {
        /// Machine-readable JSON output
        #[arg(long)]
        json: bool,
    },

    /// Manage SQL database migrations for SQLite, PostgreSQL and MySQL
    /// (`ob db migrate`, `ob db rollback`, `ob db seed`, `ob db status`)
    Db {
        #[command(subcommand)]
        command: DbCommands,
    },

    /// Install an Orbita version next to the others (the one the project pins, or the one given)
    Install {
        /// Version to install, for example 0.9.8 (default: the version in ob.lock, else the lowest [project] orbita accepts)
        version: Option<String>,

        /// Do not ask for confirmation before downloading
        #[arg(long, short = 'y')]
        yes: bool,
    },

    /// Inspect the installed Orbita versions
    #[command(name = "self")]
    SelfCmd {
        #[command(subcommand)]
        command: SelfCommands,
    },

    /// Move this project to a newer Orbita and list the BREAKING changes on the way
    #[command(
        after_help = "Examples:\n  ob upgrade --check      See what changes without installing\n  ob upgrade --yes"
    )]
    Upgrade {
        /// Upgrade to this version instead of the latest release
        #[arg(long)]
        to: Option<String>,

        /// Only report; install nothing and change no file
        #[arg(long)]
        check: bool,

        /// Do not ask for confirmation
        #[arg(long, short = 'y')]
        yes: bool,
    },

    /// Work with the AI agent files of the project
    Agent {
        #[command(subcommand)]
        command: AgentCommands,
    },

    /// Manage the global package cache
    Cache {
        #[command(subcommand)]
        command: CacheCommands,
    },

    /// Format Lua, TypeLua (.tyl), and Luax (.luax) source files
    #[command(
        after_help = "Examples:\n  ob fmt\n  ob fmt --check          Fail when a file needs formatting"
    )]
    Fmt {
        /// Check formatting without modifying files (exits non-zero if unformatted)
        #[arg(long)]
        check: bool,

        /// Files or directories to format (defaults to current directory)
        paths: Vec<PathBuf>,
    },

    /// Lint Lua, TypeLua (.tyl), Luax (.luax), and Orbita .html templates
    #[command(after_help = "Examples:\n  ob lint\n  ob lint --json")]
    Lint {
        /// Files or directories to lint (defaults to current directory)
        paths: Vec<PathBuf>,

        /// Machine-readable JSON output: `{ ok, items: [{ name, status, message }], ... }`
        #[arg(long)]
        json: bool,
    },

    /// Start the Orbita Language Server (LSP over stdio for VS Code / Zed / Neovim)
    Lsp,

    /// Run custom project commands from src/commands/ (alias for `ob run <name>`)
    Cmd {
        /// Command name (omit to list all commands in src/commands/)
        name: Option<String>,

        #[command(flatten)]
        perms: PermissionFlags,

        /// Arguments passed to the custom command
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },

    /// Print built-in offline Orbita documentation (great for AI agents & terminal workflows)
    Docs {
        /// Topic name (e.g. typelua, ob:router, ob:db, ob:cache, ob:auth, ob:cli, templates)
        topic: Option<String>,
    },

    /// Search across built-in offline Orbita documentation
    Search {
        /// Search query (e.g. jwt, join, reactive, rollback)
        query: String,
    },

    /// Run Tailwind CSS v4 standalone CLI (auto-downloaded on demand to ~/.cache/ob/tools/)
    Tailwind {
        /// Arguments forwarded directly to the Tailwind standalone CLI (e.g. -i src/app.css -o public/styles.css --watch)
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum ResourceCommand {
    /// Show what `apply` would change, without writing anything
    Diff {
        /// Resource name; every resource of the project when omitted
        name: Option<String>,
    },
    /// Rewrite the generated files and write the migration for the changes
    Apply {
        /// Resource name; every resource of the project when omitted
        name: Option<String>,
        /// Do not ask: needed when there is no terminal and `CI` is not set
        #[arg(long, short = 'y')]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum GenerateKind {
    /// Generate a modular app in src/apps/<name>/
    App {
        /// App name (e.g. billing, users)
        name: String,
    },
    /// Generate a paired route (.tyl + .html) in src/apps/<app>/routes/<path>
    Route {
        /// Target in `<app>/<path>` format (e.g. tasks/archive or tasks/[id])
        spec: String,
    },
    /// Generate a separated component (.tyl + .html + .css) in src/apps/<app>/components/<name>/
    Component {
        /// Target in `<app>/<name>` format (e.g. tasks/badge)
        spec: String,
    },
    /// Generate a model, its migration and a test: `ob g model Post title:string age:integer`
    Model {
        /// Model name (e.g. Post, BlogPost)
        name: String,
        /// Fields as `name:type[:required][:unique]`; types: string, integer, real, boolean, datetime, blob
        fields: Vec<String>,
    },
    /// Generate a resource from resources/<name>.toml (written from the fields when it is new): model, CRUD routes, validation, migration and test
    Resource {
        /// Resource name (e.g. post, blog_post)
        name: String,
        /// Fields as `name:type[:required][:unique]` for a new resource; types: string, integer, real, boolean, datetime
        fields: Vec<String>,
        /// Where the data lives: `sql` (ob:db) or `mongo` (ob:mongo)
        #[arg(long, default_value = "sql")]
        store: String,
    },
    /// Generate a sequential SQL migration in migrations/
    Migration {
        /// Migration name (e.g. add_due_date_to_tasks)
        name: String,
    },
    /// Generate a complete Auth module (Users model, Argon2id login/register/logout, signed session middleware)
    Auth,
    /// Publish the message catalogue for a language into locales/<language>.toml (`ob g locale pt-BR`)
    Locale {
        /// Language tag (e.g. pt-BR, es, fr); `en` and `pt-BR` ship translated
        language: String,
    },
    /// Copy a Heroicons icon into public/icons/ and add its CSS class: `ob g icon bell`
    Icon {
        /// Icon name (e.g. bell, arrow-up, check-circle)
        name: String,
        /// The solid style instead of the outline one
        #[arg(long)]
        solid: bool,
    },
    /// Generate a custom project command in src/commands/<name>.tyl
    Command {
        /// Command name (e.g. users:prune or report_daily)
        name: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommands {
    /// Print the fully resolved configuration (files merged, `${VAR:default}` filled in,
    /// environment overrides applied). Secrets and URL credentials are masked.
    Show {
        /// Print JSON instead of TOML
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum DbCommands {
    /// Apply all pending SQL migrations in migrations/, or with --generate write one from the models
    Migrate {
        /// Instead of applying, diff the models (`conn:table(...)`) against the database and write
        /// a migration for new tables and new columns. Nothing is applied.
        #[arg(long)]
        generate: bool,
        /// Name of the generated migration (default: schema_sync)
        #[arg(long, requires = "generate")]
        name: Option<String>,
        /// Show what would be applied and change nothing
        #[arg(long, conflicts_with = "generate")]
        dry_run: bool,
        /// Do not ask: needed when there is no terminal and `CI` is not set
        #[arg(long, short = 'y')]
        yes: bool,
        /// Do not copy a SQLite database to storage/backups/ first
        #[arg(long, conflicts_with = "generate")]
        no_backup: bool,
    },
    /// Roll back the last N applied migrations using their `-- +migrate Down` SQL
    Rollback {
        /// Number of migrations to roll back (default: 1)
        #[arg(long, default_value_t = 1)]
        steps: usize,
        /// Show what would be rolled back and change nothing
        #[arg(long)]
        dry_run: bool,
        /// Do not ask: needed when there is no terminal and `CI` is not set
        #[arg(long, short = 'y')]
        yes: bool,
        /// Do not copy a SQLite database to storage/backups/ first
        #[arg(long)]
        no_backup: bool,
    },
    /// Run the pending seeds of seeds/*.tyl in name order and record them (a project with only
    /// seeds/seed.tyl or database/seed.tyl has one seed, named `seed`)
    Seed {
        /// Run this one script, without recording it
        #[arg(conflicts_with_all = ["only", "force"])]
        path: Option<PathBuf>,
        /// Run only the seed with this name (the file name without `.tyl`)
        #[arg(long)]
        only: Option<String>,
        /// Run the selected seeds again even if they already ran or have changed
        #[arg(long)]
        force: bool,
        /// Do not ask: needed when there is no terminal and `CI` is not set
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Show applied and pending migrations
    Status {
        /// Machine-readable JSON output: `{ ok, items: [{ name, status, message }] }`
        #[arg(long)]
        json: bool,
    },
    /// Delete the expired rows of every resource that has an `expires_in` field
    Prune {
        /// Only count the expired rows
        #[arg(long)]
        dry_run: bool,
    },
    /// One command to get a database ready: open it (creating a SQLite file), apply pending
    /// migrations, and seed it the first time. Safe to run again.
    Prepare {
        /// Do not run the seed script even on a fresh database
        #[arg(long)]
        no_seed: bool,
        /// Show what would be applied and seeded, and change nothing
        #[arg(long)]
        dry_run: bool,
        /// Do not ask: needed when there is no terminal and `CI` is not set
        #[arg(long, short = 'y')]
        yes: bool,
        /// Do not copy a SQLite database to storage/backups/ first
        #[arg(long)]
        no_backup: bool,
    },
    /// Copy a SQLite database to storage/backups/ with SQLite's online backup
    /// (PostgreSQL and MySQL: use pg_dump or mysqldump)
    Backup,
}

#[derive(Debug, Subcommand)]
pub enum SelfCommands {
    /// List the installed versions, the running one and the pin of this project
    List {
        /// Machine-readable JSON output
        #[arg(long)]
        json: bool,
    },
    /// Record the running version in ob.lock as the one this project is built with
    Lock,
    /// Remove installed versions that no known project and no ob.lock needs
    Prune {
        /// Only list what would be removed
        #[arg(long)]
        dry_run: bool,

        /// Keep this many of the newest installed versions (at least 1)
        #[arg(long, default_value_t = 1)]
        keep: usize,

        /// Do not ask for confirmation
        #[arg(long, short = 'y')]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum AgentCommands {
    /// Write .geminiignore and .aiderignore (never over an existing file) and print the Claude Code and Copilot settings to paste
    Ignore,

    /// Compare the project's agent skills with the ones this `ob` carries; `--update` replaces them
    Skills {
        /// Replace the skills that differ (a changed one is kept as SKILL.md.bak)
        #[arg(long)]
        update: bool,

        /// Do not ask before replacing
        #[arg(long)]
        yes: bool,
    },

    /// Show the audit log of the commands run in agent mode, newest first
    Log {
        /// One JSON document on stdout
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum CacheCommands {
    /// Remove all packages stored in the global cache
    Clean {
        /// Preview cleanup and display reclaimable space without deleting files
        #[arg(long)]
        dry_run: bool,
    },
}
