mod actions;
mod artifacts;
mod env;
mod gateway;
mod jobs;
mod page;
mod phone;
mod quota;
mod route;
mod providers;
mod status;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_exec;

use crate::anvil_cmd;
use crate::app;
use clap::{Parser, Subcommand, ValueEnum};
use hearth_core::agy_box::BoxMode;
use hearth_core::{HearthEngine, Provider};
use std::io::Write;
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "hearth",
    version,
    about = "Hearth — lightweight multi-provider TUI & CLI (Google, Anthropic, OpenCode, OpenRouter, Mistral, Groq, Google API, Vercel)."
)]
pub struct Cli {
    /// Use rich demo data instead of scanning local sessions.
    #[arg(long, global = true)]
    pub demo: bool,

    #[command(subcommand)]
    pub command: Option<Cmd>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliProvider {
    #[value(name = "anthropic")]
    Anthropic,
    #[value(name = "claude")]
    Claude,
    #[value(name = "google")]
    Google,
    #[value(name = "agy")]
    Agy,
    #[value(name = "opencode")]
    OpenCode,
    #[value(name = "oc")]
    Oc,
    #[value(name = "openrouter")]
    OpenRouter,
    #[value(name = "or")]
    Or,
    #[value(name = "mistral")]
    Mistral,
    #[value(name = "groq")]
    Groq,
    #[value(
        name = "google-api",
        alias = "google_api",
        alias = "gemini-api",
        alias = "aistudio"
    )]
    GoogleApi,
    #[value(name = "vercel")]
    Vercel,
    /// A platform added in Settings.
    #[value(skip)]
    Added(hearth_core::platforms::PlatformId),
}

/// A provider as typed: one of the names above, or an added platform by its name or id.
pub fn cli_provider(raw: &str) -> Result<CliProvider, String> {
    if let Ok(built_in) = <CliProvider as ValueEnum>::from_str(raw, true) {
        return Ok(built_in);
    }
    let added = |raw: &str| match Provider::parse_cli(raw) {
        Some(Provider::Added(p)) => Some(CliProvider::Added(p)),
        _ => None,
    };
    let found = added(raw).or_else(|| {
        // Reading the config is what makes the added platforms' names known.
        hearth_core::HearthConfig::load(&hearth_core::HearthPaths::discover());
        added(raw)
    });
    found.ok_or_else(|| {
        let names: Vec<String> = CliProvider::value_variants().iter().filter_map(|v| Some(v.to_possible_value()?.get_name().to_string())).collect();
        format!("expected one of {}, or a platform added in Settings", names.join(", "))
    })
}

impl From<CliProvider> for Provider {
    fn from(v: CliProvider) -> Self {
        match v {
            CliProvider::Anthropic | CliProvider::Claude => Provider::Anthropic,
            CliProvider::Google | CliProvider::Agy => Provider::Google,
            CliProvider::OpenCode | CliProvider::Oc => Provider::OpenCode,
            CliProvider::OpenRouter | CliProvider::Or => Provider::OpenRouter,
            CliProvider::Mistral => Provider::Mistral,
            CliProvider::Groq => Provider::Groq,
            CliProvider::GoogleApi => Provider::GoogleApi,
            CliProvider::Vercel => Provider::Vercel,
            CliProvider::Added(p) => Provider::Added(p),
        }
    }
}

/// What a delegated agy run may do. Every agy run `send` and `handoff` start is boxed: no shell, in a fresh
/// worktree of the source checkout, checked for writes afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum BoxModeArg {
    /// Reads only: any file change fails the job (the default).
    Review,
    /// Writes in its own worktree, kept for the lead to diff; a change to the source checkout fails the job.
    Fix,
}

impl From<BoxModeArg> for BoxMode {
    fn from(v: BoxModeArg) -> Self {
        match v {
            BoxModeArg::Review => BoxMode::Review,
            BoxModeArg::Fix => BoxMode::Fix,
        }
    }
}

/// The box an agy run gets: `mode`, else review. Other providers take no `--mode`.
pub(crate) fn box_for(provider: CliProvider, mode: Option<BoxModeArg>) -> Result<Option<BoxMode>, String> {
    match (Provider::from(provider), mode) {
        (Provider::Google, mode) => Ok(Some(mode.unwrap_or(BoxModeArg::Review).into())),
        (_, None) => Ok(None),
        (p, Some(_)) => Err(format!("--mode applies to agy runs only, not {}", p.label())),
    }
}

/// Parses a CLI provider string via `hearth_core::Provider::parse_cli`.
#[allow(dead_code)]
pub fn parse_cli_provider(raw: &str) -> Option<Provider> {
    Provider::parse_cli(raw)
}

#[derive(Debug, Subcommand)]
pub enum Cmd {
    /// Launch the interactive terminal app (default).
    Tui,
    /// Fast zero-token overview of repos, Anthropic & Google sessions, quota, claims, and build lock.
    Status {
        #[arg(long)]
        quota: bool,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        repo: Option<String>,
    },
    /// Send a prompt through a configured provider (google|agy, anthropic|claude, opencode|oc, openrouter|or, mistral, groq, google-api|aistudio, vercel).
    Send {
        #[arg(short, long, value_parser = cli_provider)]
        provider: CliProvider,
        #[arg(long, default_value = "general")]
        repo: String,
        #[arg(long)]
        cwd: Option<PathBuf>,
        #[arg(short = 'r', long)]
        session: Option<String>,
        #[arg(short, long)]
        model: Option<String>,
        /// agy only: `review` (default, reads only) or `fix` (writes in its own worktree). agy runs with no shell,
        /// in a fresh worktree of --cwd (or the repo); -r is refused.
        #[arg(long, value_enum)]
        mode: Option<BoxModeArg>,
        prompt: String,
    },
    /// Relay the latest output and artifacts from one provider's session to another provider.
    Handoff {
        #[arg(long)]
        from: String,
        #[arg(long, value_parser = cli_provider)]
        to: CliProvider,
        #[arg(long)]
        model: Option<String>,
        /// To agy only: `review` (default) or `fix`, run boxed as `send` runs them.
        #[arg(long, value_enum)]
        mode: Option<BoxModeArg>,
        instruction: String,
    },
    /// Reopen any saved CLI session (Anthropic, Google, or OpenCode) interactively in its native CLI.
    Open { id: String },
    /// Claim or release a repository area so concurrent agents never overlap on the same files.
    Claim {
        repo: String,
        area: String,
        #[arg(short, long, value_parser = cli_provider, default_value = "google")]
        provider: CliProvider,
        #[arg(short = 'm', long, default_value = "active work")]
        purpose: String,
        #[arg(long)]
        release: bool,
    },
    /// Manage the machine-wide Anvil build lock (serializes heavy cargo/mvn runs).
    Lock {
        #[command(subcommand)]
        action: LockCmd,
    },
    /// The local artifacts index: plans, docs, HTML previews, data, images and diagrams any agent produced, across
    /// providers (files stay local). Filters combine; `reindex` runs one index pass now.
    Artifacts {
        /// Only this session's artifacts (full id).
        #[arg(long)]
        session: Option<String>,
        /// Only this project's (a name from `hearth env`).
        #[arg(long)]
        project: Option<String>,
        /// Text searched in titles and paths.
        #[arg(long)]
        search: Option<String>,
        /// Most rows shown, newest first (at most 1000).
        #[arg(long, default_value_t = 200)]
        limit: usize,
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        action: Option<ArtifactsCmd>,
    },
    /// List Nano Banana / generated image artifacts discovered across sessions.
    Gallery {
        #[arg(long)]
        repo: Option<String>,
    },
    /// Show combined Google quota, the Claude plan reading + local token & timing breakdown by repo and provider.
    Usage,
    /// The Claude plan reading route picking uses (with its age and source); `report` stores a new one.
    Quota {
        #[command(subcommand)]
        action: Option<QuotaCmd>,
    },
    /// Zero-token health check verifying agy/claude/opencode binaries, key files, Lore bridge, repos, ~/.hearth state, build lock, claims, and quota freshness.
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// List all configured providers, CLI slugs, modes, default models, and binary/key status (never prints secrets).
    Providers {
        #[arg(long)]
        json: bool,
    },
    /// This machine's identity: name, OS, providers, allow-listed projects, sessions and Anvil (local only, no secrets).
    Env {
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        action: Option<EnvCmd>,
    },
    /// The gateway for phones and other PCs: `on`, `off`, `status` and `renew` its certificate. Each takes effect at once.
    Gateway {
        #[command(subcommand)]
        action: GatewayCmd,
    },
    /// Pair another machine: print a one-time code and address (`--name` names the device), or `list` / `revoke <device>`.
    Pair {
        /// The device's name (else it names itself when it pairs).
        #[arg(long)]
        name: Option<String>,
        #[command(subcommand)]
        action: Option<PairCmd>,
    },
    /// The other PCs this one watches, and whether each answers; `add <code>` connects one, `rm <name>` forgets one.
    Machines {
        #[command(subcommand)]
        action: Option<MachinesCmd>,
    },
    /// Route picking: which model on which account should do a role's work right now.
    Route {
        #[command(subcommand)]
        action: RouteCmd,
    },
    /// Concise zero-token triage of sessions needing attention, claim overlaps, and held build lock.
    Triage {
        #[arg(long)]
        json: bool,
    },
    /// Holds one answer so that it goes on without Hearth's window. Hearth starts it by itself.
    #[command(hide = true)]
    Hold { id: String },
    /// Sees a handed-over task through. The tool `hearth_hand_over` starts it.
    #[command(hide = true, name = "hand-over-program")]
    HandOverProgram,
    /// Answers phones while the gateway is on. `hearth serve` starts and ends it.
    #[command(hide = true, name = "gateway-program")]
    GatewayProgram,
    /// Run the Anvil queue and agent mailbox service (the one writer). Started automatically by `run` when needed.
    Serve {
        /// Another tool's lock file to count as a held slot (read only; remembered in ~/.hearth/anvil.json).
        #[arg(long)]
        external_lock: Option<PathBuf>,
        /// Stop the running service.
        #[arg(long)]
        stop: bool,
    },
    /// Run a command in an Anvil slot: wait for room, run with the slot's cores, measure it, release it.
    ///
    /// For a long job, start this in the background and wait with `hearth wait 10m --slot <N>`, never with `sleep`: a
    /// message then reaches you.
    Run(crate::anvil_cmd::RunArgs),
    /// Wait for a time, a slot, or a message for your session, whichever comes first. Use it instead of `sleep`.
    ///
    /// `hearth wait 7m` ends after 7 minutes, `hearth wait 7m --slot 12` also when slot 12 ends; a message ends either
    /// early and is printed (exit 0). `hearth wait 12` waits for the turn of a slot you asked for and keeps it: exit 0
    /// is its turn, 75 means a message came first.
    Wait(crate::anvil_cmd::WaitArgs),
    /// The worktrees of boxed agy fix jobs: `list`, and `clean` (also run at the start of every boxed agy run).
    Jobs {
        #[command(subcommand)]
        action: JobsCmd,
    },
    /// A checkout and branch per session (`hearth/<slug>`), outside the repository.
    #[command(subcommand)]
    Worktree(WorktreeCmd),
    /// Show the Anvil queue: what runs, what waits, and the machine's budget.
    ///
    /// Short-job backfill (~/.hearth/anvil.json: "backfill": true, "short_job_minutes": 1-15, default 10; off by
    /// default, read when serve starts): when the head of the queue cannot start yet, a job behind it with a
    /// --max-minutes of at most short_job_minutes may start now, if it fits the free cores and RAM, no exclusive job
    /// runs, it is not exclusive, and its cap ends before any running job is projected to end. It never passes an
    /// exclusive head: a benchmark starts the moment the machine is free. On an idle machine a long head (over 30
    /// min, not exclusive, not --build-lock, waiting under 15 min) may let one short job (a cap of at most a quarter
    /// of the head's length) go first, once. Such slots are marked "backfilled".
    Anvil {
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        action: Option<crate::anvil_cmd::AnvilCmd>,
    },
    /// Read a session's agent mailbox (marks messages read unless --peek).
    Inbox {
        /// The receiving session's full id (not needed with --id or --hook).
        #[arg(long, required_unless_present_any = ["id", "hook"])]
        session: Option<String>,
        /// One message by id, with its whole body.
        #[arg(long, conflicts_with_all = ["hook", "wait", "all"])]
        id: Option<i64>,
        /// Run as a harness hook: `stop` (Claude Code Stop), `context` (UserPromptSubmit), `tool` (PostToolUse), `agy-pre`/`agy-stop` (Antigravity), `text` (bare digest, for plugins). Reads the
        /// hook's JSON on stdin and prints a digest of new mail, or nothing for an empty inbox.
        #[arg(long, value_enum, conflicts_with_all = ["wait", "all", "peek", "json"])]
        hook: Option<crate::inbox_hook::HookArg>,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        peek: bool,
        /// Wait for a new message (checked every second, no tokens spent), then read it.
        #[arg(long)]
        wait: bool,
        /// With --wait: give up after this many seconds.
        #[arg(long)]
        timeout: Option<u64>,
        #[arg(long)]
        json: bool,
    },
    /// What a session sent, newest first, and when each message was read.
    Outbox {
        /// The sending session's full id.
        #[arg(long)]
        session: String,
        #[arg(long, default_value_t = 20)]
        limit: u32,
        #[arg(long)]
        json: bool,
    },
    /// Leave a message in another live session's mailbox (never resumes its transcript).
    Msg {
        /// The receiving session's full id, its short name from `hearth agents`, or `person`: whoever uses Hearth's window.
        #[arg(long)]
        to: String,
        /// Your own session id (or short name), so the receiver can answer.
        #[arg(long)]
        from: Option<String>,
        #[arg(short, long, value_parser = cli_provider)]
        provider: Option<CliProvider>,
        #[arg(long, value_parser = cli_provider)]
        to_provider: Option<CliProvider>,
        #[arg(long)]
        repo: Option<String>,
        /// The message asks for work: a turn woken for it may write or build in the session's own permission mode.
        #[arg(long, value_enum)]
        needs: Option<crate::anvil_cmd::NeedsArg>,
        #[arg(required = true, trailing_var_arg = true)]
        body: Vec<String>,
    },
    /// Hang a session under a lead in the lead tree (`--to <child> --from <lead>`), or take it off (`--end`).
    Delegate {
        /// The child: a full session id, or its short name from `hearth agents`.
        #[arg(long)]
        to: String,
        /// The lead (required unless `--end`; with `--end`, only that link ends).
        #[arg(long, required_unless_present = "end")]
        from: Option<String>,
        /// End the link instead of making one.
        #[arg(long)]
        end: bool,
    },
    /// Mail that reaches agents by itself: `auto on|off|status` (serve wakes idle sessions) and `log`.
    Mail {
        #[command(subcommand)]
        action: crate::mail_cmd::MailCmd,
    },
    /// Live sessions with the short names `hearth msg --to` accepts.
    Agents {
        #[arg(long)]
        json: bool,
        /// Every closed one too, also those of one quick prompt, such as `claude --print` calls.
        #[arg(long)]
        all: bool,
    },
    /// Open, inspect, drive and screenshot local dev-server pages in Hearth's window (loopback only).
    Page(page::PageArgs),
    /// See and drive an Android emulator, or a phone by cable that you allowed: one agent at a time.
    Phone(phone::PhoneArgs),
    /// Mirror Claude Code statusLine rate_limits to ~/.hearth/claude-quota.json and forward stdin/stdout to a wrapped statusline command.
    StatuslineTee {
        /// Wrapped statusline command and arguments (pass after `--`).
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum JobsCmd {
    /// The kept fix worktrees Hearth recorded: path, source, age.
    List,
    /// Remove the recorded fix worktrees whose diff is in their source checkout already, or that are older than
    /// --older-than-hours (default 48), saving each diff as a patch under ~/.hearth/agy-jobs/patches first. Only
    /// worktrees Hearth made and recorded are touched.
    Clean {
        #[arg(long, default_value_t = hearth_core::agy_box::jobs::FIX_MAX_AGE_HOURS)]
        older_than_hours: i64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum ArtifactsCmd {
    /// Run one index pass now (sessions updated since the last pass; `--full` scans every stored session again).
    Reindex {
        #[arg(long)]
        full: bool,
        /// Print the pass's counts as JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum GatewayCmd {
    On {
        /// Encrypted, and for the phones on this PC's private networks and Tailscale. Without it: as the settings say.
        #[arg(long)]
        phones: bool,
    },
    Off,
    /// Whether a phone can reach this PC now, and if not, why.
    Status,
    /// Make a new certificate, when the one there is was lost or may be known to somebody else. Every phone has to be
    /// paired again.
    Renew,
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum PairCmd {
    /// Paired devices (names, scope, last used; never tokens).
    List,
    /// End a device's token.
    Revoke { device: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum MachinesCmd {
    /// Connect to another PC with the code it shows in Settings, Phones, Add a Phone (`HEARTH1/...`).
    Add { code: String },
    /// Forget a PC.
    Rm { name: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum RouteCmd {
    /// The first entry of a role's list whose route is installed, logged in, above its quota floor and allowed for the
    /// project. Prints why each earlier entry was skipped; exits non-zero when nothing qualifies.
    Pick {
        #[arg(long)]
        role: String,
        /// A project on this machine's list (a private project refuses third-party routes).
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Each role's list with the live quota beside each route.
    List {
        #[arg(long)]
        role: Option<String>,
        #[arg(long)]
        project: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Subcommand)]
pub enum QuotaCmd {
    /// Store a reading of the Claude plan's usage, as a session read it (desktop sessions don't run the statusline).
    /// Route picking uses it like a statusline reading: a window below its floor skips, a passed reset counts as
    /// reset, and a reading older than the configured age or with the 5-hour window used above the configured
    /// threshold (`routes.claude_uncertain_after_minutes` and `routes.claude_uncertain_five_hour_used_percent`,
    /// defaults 120 min and 80%) makes agy routes preferred. Both reset times are required.
    Report {
        /// The route read: only `claude-plan`.
        #[arg(value_enum)]
        route: ReportRoute,
        /// Percent of the 5-hour window used, 0 to 100 (e.g. 93 or 93.5).
        #[arg(long, value_parser = parse_used)]
        five_hour_used: f64,
        /// Percent of the weekly window used, 0 to 100.
        #[arg(long, value_parser = parse_used)]
        weekly_used: f64,
        /// When the 5-hour window resets, local time: HH:MM, 'Fri 10:00', '2026-12-24 10:00' or RFC 3339.
        #[arg(long)]
        five_hour_resets: String,
        /// When the weekly window resets, in the same forms.
        #[arg(long)]
        weekly_resets: String,
        /// Who read it, shown as "reported by <source>" (default `cli`).
        #[arg(long)]
        source: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ReportRoute {
    #[value(name = "claude-plan")]
    ClaudePlan,
}

fn parse_used(s: &str) -> Result<f64, String> {
    hearth_core::claude::parse_used_percent(s)
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum EnvCmd {
    /// The allow-listed projects.
    #[command(subcommand)]
    Project(EnvProjectCmd),
    /// Set this machine's name (lowercased, spaces become `-`).
    Name { name: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum EnvProjectCmd {
    /// Allow a git repository on this machine.
    Add {
        path: PathBuf,
        /// Free and local models are refused on this project.
        #[arg(long)]
        private: bool,
        /// Sessions work in the project's own folder instead of a worktree.
        #[arg(long)]
        same_folder: bool,
    },
    /// Take a project off the list, by name.
    Rm { name: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum WorktreeCmd {
    /// Make `hearth/<slug>` from the current HEAD (or --base) in `~/.hearth/worktrees/<repo>/<slug>`; prints its path.
    New {
        /// What the session is for; it becomes the slug ("Fix the paste" → fix-the-paste).
        title: String,
        /// The repository (default: the current folder).
        #[arg(long)]
        repo: Option<PathBuf>,
        /// Commit or branch to start from.
        #[arg(long)]
        base: Option<String>,
    },
    /// Hearth's worktrees of the repository.
    List {
        #[arg(long)]
        repo: Option<PathBuf>,
        /// Also each branch's pull request and checks (through `gh`).
        #[arg(long)]
        prs: bool,
    },
    /// Remove a worktree's folder; its branch stays unless --delete-branch. Refuses uncommitted changes unless --force.
    Rm {
        slug: String,
        #[arg(long)]
        repo: Option<PathBuf>,
        #[arg(long)]
        force: bool,
        /// Delete the associated `hearth/<slug>` branch after removing the worktree.
        #[arg(long)]
        delete_branch: bool,
    },
    /// List all tracked worktrees from SQLite with repo, branch, status, and dirty flag.
    Status {
        /// Show only active tracked worktrees.
        #[arg(long)]
        active_only: bool,
    },
    /// Reconcile missing worktree directories in SQLite and run `git worktree prune` on known repos.
    Prune,
}

#[derive(Debug, Subcommand)]
pub enum LockCmd {
    Status,
    Acquire {
        repo: String,
        #[arg(short, long, value_parser = cli_provider, default_value = "google")]
        provider: CliProvider,
        command: String,
    },
    Release,
}

pub fn execute(cli: Cli) -> Result<(), String> {
    if let Some(Cmd::Hold { id }) = &cli.command {
        // Nothing else is loaded: one of these runs for each answer.
        return hearth_core::holder::hold(&hearth_core::HearthPaths::discover(), id);
    }
    if let Some(Cmd::GatewayProgram) = &cli.command {
        return hearth_core::gateway::run_program(&hearth_core::HearthPaths::discover());
    }
    let engine = HearthEngine::discover();
    execute_with_engine(cli, engine, &mut std::io::stdout())
}

fn execute_with_engine(cli: Cli, engine: HearthEngine, out: &mut impl Write) -> Result<(), String> {
    match cli.command.unwrap_or(Cmd::Tui) {
        Cmd::Tui => app::run_tui(engine, cli.demo),
        Cmd::Hold { id } => hearth_core::holder::hold(&engine.paths.raw, &id),
        Cmd::GatewayProgram => hearth_core::gateway::run_program(&engine.paths.raw),
        Cmd::HandOverProgram => {
            let task = serde_json::from_reader(std::io::stdin().lock()).map_err(|e| format!("read the task: {e}"))?;
            hearth_core::hand_over::run(&engine, &task)
        }
        Cmd::Serve { external_lock, stop } => {
            anvil_cmd::cmd_serve(&engine.paths.raw, external_lock, stop, out)
        }
        Cmd::Run(args) => {
            let code = anvil_cmd::cmd_run(&engine.paths.raw, &args, out)?;
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        Cmd::Wait(args) => {
            let code = anvil_cmd::cmd_wait(&engine.paths.raw, &args, out)?;
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        Cmd::Anvil { json, action: None } => anvil_cmd::cmd_anvil(&engine.paths.raw, json, out),
        Cmd::Anvil { action: Some(action), .. } => anvil_cmd::cmd_anvil_action(&engine.paths.raw, action, out),
        Cmd::Worktree(cmd) => actions::cmd_worktree(&engine, cmd, out),
        Cmd::Jobs { action } => jobs::cmd_jobs(&engine.paths.raw, action, chrono::Utc::now(), out),
        Cmd::Inbox { session, all, peek, wait, timeout, json, id, hook } => {
            if let Some(kind) = hook {
                return crate::inbox_hook::cmd_inbox_hook(
                    &engine.paths.raw,
                    kind,
                    &mut std::io::stdin().lock(),
                    out,
                );
            }
            if let Some(id) = id {
                return anvil_cmd::cmd_message(&engine.paths.raw, id, peek, json, out);
            }
            let session =
                session.ok_or("hearth inbox needs --session <id> (or --id N, or --hook)")?;
            anvil_cmd::cmd_inbox(
                &engine.paths.raw,
                anvil_cmd::InboxArgs {
                    session: &session,
                    all,
                    peek,
                    wait,
                    timeout_secs: timeout,
                    json,
                },
                out,
            )
        }
        Cmd::Outbox { session, limit, json } => {
            anvil_cmd::cmd_outbox(&engine.paths.raw, &session, limit, json, out)
        }
        Cmd::Msg { to, from, provider, to_provider, repo, needs, body } => anvil_cmd::cmd_msg(
            &engine.paths.raw,
            anvil_cmd::MsgArgs {
                to: &to,
                from: from.as_deref(),
                provider,
                to_provider,
                repo: repo.as_deref(),
                body: &body.join(" "),
                needs,
            },
            out,
        ),
        Cmd::Delegate { to, from, end } => {
            anvil_cmd::cmd_delegate(&engine.paths.raw, &to, from.as_deref(), end, out)
        }
        Cmd::Mail { action } => crate::mail_cmd::cmd_mail(&engine.paths.raw, action, out),
        Cmd::Agents { json, all } => crate::mail_cmd::cmd_agents(&engine.paths.raw, json, all, out),
        Cmd::Page(args) => page::cmd_page(&engine.paths.raw, args, out),
        Cmd::Phone(args) => {
            let code = phone::run(args, &engine.paths.raw);
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        Cmd::Status { quota, json, repo } => {
            status::cmd_status(&engine, cli.demo, quota, json, repo.as_deref(), out)
        }
        Cmd::Send { provider, repo, cwd, session, model, mode, prompt } => {
            let boxed = box_for(provider, mode)?;
            actions::cmd_send(&engine, provider, repo, cwd, session, model, boxed, prompt, out)
        }
        Cmd::Handoff { from, to, model, mode, instruction } => {
            let boxed = box_for(to, mode)?;
            actions::cmd_handoff(&engine, &from, to, model, boxed, instruction, out)
        }
        Cmd::Open { id } => actions::cmd_open(&engine, &id),
        Cmd::Claim { repo, area, provider, purpose, release } => {
            actions::cmd_claim(&engine, &repo, &area, provider, &purpose, release, out)
        }
        Cmd::Lock { action } => actions::cmd_lock(&engine, action, out),
        Cmd::Artifacts { session, project, search, limit, json, action } => artifacts::cmd_artifacts(
            &engine,
            artifacts::ListArgs { session, project, search, limit, json },
            action,
            out,
        ),
        Cmd::Gallery { repo } => status::cmd_gallery(&engine, repo.as_deref(), out),
        Cmd::Usage => status::cmd_usage_inner(&engine, true, out),
        Cmd::Quota { action } => quota::cmd_quota(&engine.paths.raw, action, chrono::Utc::now(), out),
        Cmd::Doctor { json } => status::cmd_doctor(&engine, json, out),
        Cmd::Providers { json } => providers::cmd_providers(&engine, json, out),
        Cmd::Env { json, action } => env::cmd_env(&engine, cli.demo, json, action, out),
        Cmd::Gateway { action } => gateway::cmd_gateway(&engine, action, out),
        Cmd::Pair { name, action } => gateway::cmd_pair(&engine, name, action, out),
        Cmd::Machines { action } => gateway::cmd_machines(&engine, action, out),
        Cmd::Route { action } => route::cmd_route(&engine, action, out),
        Cmd::Triage { json } => status::cmd_triage(&engine, cli.demo, json, out),
        Cmd::StatuslineTee { command } => {
            let code = crate::statusline_tee::cmd_statusline_tee(
                &engine.paths.raw.hearth_state_dir,
                &command,
                &mut std::io::stdin().lock(),
                out,
            )?;
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
    }
}
