//! RustCraft headless CLI.
//!
//! Gives humans and external coding agents access to the same project and
//! Cargo services the IDE uses, without requiring the GUI or MCP.

use std::{
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
};

use clap::{Args, Parser, Subcommand, ValueEnum};
use rustcraft_cargo::{
    CargoEvent, CargoRequest, CargoRunner, CargoSubcommand, OutputStream,
};
use rustcraft_core::{
    permissions::{Capability, PermissionLevel, PermissionManager},
    tools::ToolRegistry,
};
use rustcraft_mcp::McpServer;
use rustcraft_project::{
    ARCHIVE_EXTENSION, CreateProjectRequest, EngineArch, ProjectCategory, RustProject,
    create_project, export_project, import_project, scan_file_tree, toolchain,
};
use rustcraft_tools::register_default_tools;

#[derive(Parser, Debug)]
#[command(
    name = "rustcraft-cli",
    version,
    about = "RustCraft headless CLI: project tools and Cargo commands for humans and coding agents"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Show information about a Rust project.
    Info {
        /// Project directory (defaults to the current directory).
        path: Option<PathBuf>,
        /// Print machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// List project files, skipping build output and VCS directories.
    Tree {
        /// Project directory (defaults to the current directory).
        path: Option<PathBuf>,
        /// Maximum number of entries.
        #[arg(long, default_value_t = 500)]
        max: usize,
    },
    /// Create a new project from a RustCraft template.
    New {
        /// Project name (also the folder name).
        name: String,
        /// Template category.
        #[arg(long, value_enum, default_value_t = CategoryArg::Cli)]
        category: CategoryArg,
        /// Directory that will contain the project folder.
        #[arg(long)]
        parent: Option<PathBuf>,
        /// Engine architecture (only for --category engine).
        #[arg(long, value_enum, default_value_t = EngineArg::Library)]
        engine_arch: EngineArg,
    },
    /// Run `cargo build`.
    Build(CargoArgs),
    /// Run `cargo check`.
    Check(CargoArgs),
    /// Run `cargo test`.
    Test(CargoArgs),
    /// Run `cargo run`.
    Run(CargoArgs),
    /// Run `cargo bench`.
    Bench(CargoArgs),
    /// Run `cargo clippy`.
    Clippy(CargoArgs),
    /// Run `cargo fmt`.
    Fmt(CargoArgs),
    /// Export a project as a compressed .rcraft bundle.
    Export {
        /// Project directory (defaults to the current directory).
        path: Option<PathBuf>,
        /// Output archive path.
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Extract a .rcraft project bundle.
    Import {
        /// Bundle file to extract.
        archive: PathBuf,
        /// Destination directory (defaults to the current directory).
        #[arg(short, long)]
        dest: Option<PathBuf>,
    },
    /// Run the MCP server (JSON-RPC over stdio) for external agents.
    Mcp {
        /// Project directory (defaults to the current directory).
        path: Option<PathBuf>,
        /// Allow file edits without an interactive approval prompt.
        #[arg(long)]
        allow_edits: bool,
        /// Serve MCP over HTTP instead of stdio (loopback addresses only).
        #[arg(long, value_name = "ADDR")]
        http: Option<String>,
        /// Bearer token required by the HTTP transport.
        #[arg(long, requires = "http")]
        token: Option<String>,
    },
    /// Use the shared IDE tools directly (for agents without MCP).
    Tools {
        #[command(subcommand)]
        command: ToolsCommand,
    },
}

#[derive(Subcommand, Debug)]
enum ToolsCommand {
    /// List the available tools.
    List {
        /// Print machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Call one tool with JSON input.
    Call {
        /// Tool name (see `tools list`).
        name: String,
        /// JSON object passed as the tool input (default: {}).
        #[arg(long)]
        input: Option<String>,
        /// Project directory (defaults to the current directory).
        path: Option<PathBuf>,
        /// Allow file edits without an interactive approval prompt.
        #[arg(long)]
        allow_edits: bool,
    },
}

#[derive(Args, Debug)]
struct CargoArgs {
    /// Project directory (defaults to the current directory).
    path: Option<PathBuf>,
    /// Restrict to one workspace package.
    #[arg(long)]
    package: Option<String>,
    /// Extra arguments forwarded to the Cargo subcommand.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    extra: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum CategoryArg {
    Cli,
    Desktop,
    Library,
    Engine,
    OsKernel,
    WebService,
    Embedded,
    Game,
    Workspace,
    Extension,
}

impl CategoryArg {
    fn to_category(self) -> ProjectCategory {
        match self {
            CategoryArg::Cli => ProjectCategory::Cli,
            CategoryArg::Desktop => ProjectCategory::Desktop,
            CategoryArg::Library => ProjectCategory::Library,
            CategoryArg::Engine => ProjectCategory::Engine,
            CategoryArg::OsKernel => ProjectCategory::OsKernel,
            CategoryArg::WebService => ProjectCategory::WebService,
            CategoryArg::Embedded => ProjectCategory::Embedded,
            CategoryArg::Game => ProjectCategory::Game,
            CategoryArg::Workspace => ProjectCategory::Workspace,
            CategoryArg::Extension => ProjectCategory::Extension,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum EngineArg {
    Library,
    Binary,
    Workspace,
}

impl EngineArg {
    fn to_arch(self) -> EngineArch {
        match self {
            EngineArg::Library => EngineArch::Library,
            EngineArg::Binary => EngineArch::Binary,
            EngineArg::Workspace => EngineArch::Workspace,
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::Info { path, json } => cmd_info(&dir_or_cwd(path), json),
        Command::Tree { path, max } => cmd_tree(&dir_or_cwd(path), max),
        Command::New {
            name,
            category,
            parent,
            engine_arch,
        } => cmd_new(
            &dir_or_cwd(parent),
            &name,
            category.to_category(),
            engine_arch.to_arch(),
        ),
        Command::Build(args) => run_cargo(CargoSubcommand::Build, args),
        Command::Check(args) => run_cargo(CargoSubcommand::Check, args),
        Command::Test(args) => run_cargo(CargoSubcommand::Test, args),
        Command::Run(args) => run_cargo(CargoSubcommand::Run, args),
        Command::Bench(args) => run_cargo(CargoSubcommand::Bench, args),
        Command::Clippy(args) => run_cargo(CargoSubcommand::Clippy, args),
        Command::Fmt(args) => run_cargo(CargoSubcommand::Fmt, args),
        Command::Export { path, output } => cmd_export(&dir_or_cwd(path), &output),
        Command::Import { archive, dest } => cmd_import(&archive, &dir_or_cwd(dest)),
        Command::Mcp {
            path,
            allow_edits,
            http,
            token,
        } => run_mcp(&dir_or_cwd(path), allow_edits, http, token),
        Command::Tools { command } => run_tools(command),
    }
}

fn dir_or_cwd(path: Option<PathBuf>) -> PathBuf {
    path.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

fn cmd_info(dir: &Path, json: bool) -> ExitCode {
    let project = match RustProject::open(dir) {
        Ok(project) => project,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    let tools = toolchain::detect(Some(dir));

    if json {
        let payload = serde_json::json!({
            "root": project.root(),
            "name": project.display_name(),
            "kind": project.kind.label(),
            "edition": project.manifest.edition,
            "version": project.manifest.version,
            "workspace_members": project.manifest.members,
            "toolchain": tools.active,
            "installed_toolchains": tools.installed.iter().map(|t| &t.name).collect::<Vec<_>>(),
            "targets": tools.targets,
        });
        println!("{}", serde_json::to_string_pretty(&payload).unwrap_or_default());
    } else {
        println!("name:      {}", project.display_name());
        println!("root:      {}", project.root().display());
        println!("kind:      {}", project.kind.label());
        if let Some(edition) = &project.manifest.edition {
            println!("edition:   {edition}");
        }
        if let Some(toolchain) = &tools.active {
            println!("toolchain: {toolchain}");
        }
        if !project.manifest.members.is_empty() {
            println!("members:   {}", project.manifest.members.join(", "));
        }
    }
    ExitCode::SUCCESS
}

fn cmd_tree(dir: &Path, max: usize) -> ExitCode {
    if !dir.is_dir() {
        eprintln!("error: not a directory: {}", dir.display());
        return ExitCode::FAILURE;
    }
    for entry in scan_file_tree(dir, max) {
        let indent = "  ".repeat(entry.depth);
        let marker = if entry.is_dir { "/" } else { "" };
        println!("{indent}{}{marker}", entry.name);
    }
    ExitCode::SUCCESS
}

fn cmd_export(project: &Path, output: &Path) -> ExitCode {
    let mut output = output.to_path_buf();
    if output.extension().is_none() {
        output.set_extension(ARCHIVE_EXTENSION);
    }
    match export_project(project, &output) {
        Ok(manifest) => {
            println!("exported '{}' to {}", manifest.name, output.display());
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_import(archive: &Path, destination: &Path) -> ExitCode {
    match import_project(archive, destination) {
        Ok(root) => {
            println!("extracted to {}", root.display());
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_new(parent: &Path, name: &str, category: ProjectCategory, engine_arch: EngineArch) -> ExitCode {
    let mut request = CreateProjectRequest::new(parent, name, category);
    request.engine_arch = engine_arch;
    match create_project(&request) {
        Ok(root) => {
            println!("created {} ({})", root.display(), category.label());
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run_cargo(subcommand: CargoSubcommand, args: CargoArgs) -> ExitCode {
    let root = dir_or_cwd(args.path);
    if !root.join("Cargo.toml").exists() {
        eprintln!("error: no Cargo.toml in {}", root.display());
        return ExitCode::FAILURE;
    }
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("error: cannot start async runtime: {err}");
            return ExitCode::FAILURE;
        }
    };

    runtime.block_on(async move {
        let runner = CargoRunner::new(&root);
        let mut request = CargoRequest::new(subcommand);
        if let Some(package) = args.package {
            request = request.package(package);
        }
        request.extra_args = args.extra;

        let result = runner
            .run(&request, |event| match event {
                CargoEvent::Output { stream, line } => match stream {
                    OutputStream::Stdout => println!("{line}"),
                    OutputStream::Stderr => eprintln!("{line}"),
                },
                CargoEvent::Diagnostic(diagnostic) => {
                    eprintln!("{}", diagnostic.summary());
                }
            })
            .await;

        match result {
            Ok(outcome) => {
                println!(
                    "\n{} ({:.1}s, exit {:?})",
                    if outcome.success { "finished successfully" } else { "failed" },
                    outcome.duration.as_secs_f32(),
                    outcome.exit_code
                );
                if outcome.success {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                }
            }
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        }
    })
}

/// Run the MCP server for external agents (stdio by default, optional HTTP).
fn run_mcp(
    dir: &Path,
    allow_edits: bool,
    http: Option<String>,
    token: Option<String>,
) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    runtime.block_on(async {
        let permissions = project_permissions(dir, allow_edits);
        let mut registry = ToolRegistry::new();
        register_default_tools(&mut registry);
        let server = Arc::new(McpServer::new(registry, dir, permissions));

        if let Some(addr) = http {
            let Some(token) = token.filter(|token| !token.trim().is_empty()) else {
                eprintln!("error: --http requires a non-empty --token");
                return ExitCode::FAILURE;
            };
            let addr: std::net::SocketAddr = match addr.parse() {
                Ok(addr) => addr,
                Err(err) => {
                    eprintln!("error: invalid address '{addr}': {err}");
                    return ExitCode::FAILURE;
                }
            };
            let listener = match tokio::net::TcpListener::bind(addr).await {
                Ok(listener) => listener,
                Err(err) => {
                    eprintln!("error: cannot listen on {addr}: {err}");
                    return ExitCode::FAILURE;
                }
            };
            eprintln!("RustCraft MCP server listening on http://{addr}/mcp");
            return match rustcraft_mcp::serve_http(server, listener, token).await {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("error: {err}");
                    ExitCode::FAILURE
                }
            };
        }

        match server.serve_stdio().await {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        }
    })
}

/// Permission policy for headless tool use.
fn project_permissions(dir: &Path, allow_edits: bool) -> Arc<PermissionManager> {
    let permissions = Arc::new(PermissionManager::new(dir));
    if allow_edits {
        let mut rules = permissions.rules();
        rules.set(Capability::EditFiles, PermissionLevel::Allow);
        rules.set(Capability::DeleteFiles, PermissionLevel::Allow);
        permissions.set_rules(rules);
    }
    permissions
}

/// List the shared tools or run one of them, for agents without MCP.
fn run_tools(command: ToolsCommand) -> ExitCode {
    let mut registry = ToolRegistry::new();
    register_default_tools(&mut registry);
    match command {
        ToolsCommand::List { json } => {
            if json {
                let tools: Vec<_> = registry
                    .list()
                    .into_iter()
                    .map(|tool| {
                        serde_json::json!({
                            "name": tool.name(),
                            "description": tool.description(),
                            "inputSchema": tool.input_schema(),
                        })
                    })
                    .collect();
                println!("{}", serde_json::json!({ "tools": tools }));
            } else {
                for tool in registry.list() {
                    println!("{}\t{}", tool.name(), tool.description());
                }
            }
            ExitCode::SUCCESS
        }
        ToolsCommand::Call {
            name,
            input,
            path,
            allow_edits,
        } => {
            let dir = dir_or_cwd(path);
            let input = match input {
                Some(raw) => match serde_json::from_str(&raw) {
                    Ok(input) => input,
                    Err(err) => {
                        eprintln!("error: invalid JSON input: {err}");
                        return ExitCode::FAILURE;
                    }
                },
                None => serde_json::json!({}),
            };
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            runtime.block_on(async {
                let permissions = project_permissions(&dir, allow_edits);
                match rustcraft_tools::call_tool(&registry, &dir, permissions, &name, input).await {
                    Ok(output) => {
                        print!("{}", output.content);
                        if !output.content.ends_with('\n') {
                            println!();
                        }
                        ExitCode::SUCCESS
                    }
                    Err(err) => {
                        eprintln!("error: {err}");
                        ExitCode::FAILURE
                    }
                }
            })
        }
    }
}
