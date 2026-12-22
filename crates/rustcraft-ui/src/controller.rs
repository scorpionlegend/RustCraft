//! Wires Slint callbacks to IDE services.
//!
//! All mutable state lives in [`Inner`] on the UI thread. Background work
//! (Cargo, toolchain detection) sends snapshots back through
//! `slint::invoke_from_event_loop` / `upgrade_in_event_loop`.

use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex},
};

use slint::{ComponentHandle, Model, ModelRc, VecModel, Weak};
use tokio::{
    runtime::Handle,
    sync::{broadcast, mpsc},
    task::JoinHandle,
};

use rustcraft_agent::{AgentEngine, AgentMode, OpenAiCompatibleProvider, PermissionBroker};
use rustcraft_cargo::{
    CargoDiagnostic, CargoEvent, CargoRequest, CargoRunner, CargoSubcommand, DiagnosticSeverity,
};
use rustcraft_core::{
    config::{ChatBackend as ConfigChatBackend, RustCraftConfig},
    edits::ProposalBroker,
    events::IdeEvent,
    permissions::PermissionManager,
    recents::RecentProjects,
    theme::{ThemeConfig, parse_hex_color},
    tools::{ToolContext, ToolRegistry},
};
use rustcraft_debug::DebugClient;
use rustcraft_editor::{EditorSession, SearchOptions, TokenKind, highlight_rust};
use rustcraft_git::GitRepo;
use rustcraft_lsp::{LspClient, LspError};
use rustcraft_mcp::McpServer;
use rustcraft_opencode::{OpenCodeClient, OpenCodeEvent, PermissionDecision};
use rustcraft_plugin::PluginHost;
use rustcraft_project::{
    ARCHIVE_EXTENSION, CreateProjectRequest, EngineArch, ProjectCategory, RustProject,
    create_project, export_project, import_project, scan_file_tree, template_preview, toolchain,
};
use rustcraft_terminal::{TerminalColor, TerminalSession, TerminalSnapshot};
use rustcraft_tools::register_default_tools;

use crate::{
    App, CaretPos, CategoryInfo, ChatMessage, CodeSpan, CompletionItemData, DiagnosticItem,
    DiffLine as UiDiffLine, EditorCommand, EditorTab, ExplorerEntry, GitBranchItem, GitCommitItem,
    GitFileItem, MenuItemData, PluginItem, RecentEntry, SelectionRect, TerminalKey,
    TerminalRunData, Theme, ToolchainItem, UnderlineRect,
    chat::{Backend, ChatEntry, ChatEvent, ChatState, PendingPermission, ROLE_USER},
    documents::{Document, DocumentSet, display_path},
    tree_view::{TreeViewState, visible_entries},
};

/// Entry point used by `main`.
pub struct AppController;

impl AppController {
    /// Build the controller, wire all callbacks and open the initial project.
    pub fn new(ui: Weak<App>, runtime: Handle) {
        let recents_path = RecentProjects::default_path();
        let recents = recents_path
            .as_deref()
            .map(|path| RecentProjects::load(path).unwrap_or_default())
            .unwrap_or_default();

        let theme_path = ThemeConfig::default_path().unwrap_or_else(|| PathBuf::from("theme.toml"));
        let theme = ThemeConfig::load(&theme_path).unwrap_or_default();
        if !theme_path.exists() {
            // Write the defaults so users can discover and edit every key.
            let _ = theme.save(&theme_path);
        }
        let syntax = SyntaxPalette::from_config(&theme);

        let config_path = RustCraftConfig::default_path();
        let config = config_path
            .as_deref()
            .map(|path| RustCraftConfig::load(path).unwrap_or_default())
            .unwrap_or_default();
        let mut chat = ChatState::default();
        chat.backend = match config.agent.preferred_backend {
            ConfigChatBackend::OpenCode => Backend::OpenCode,
            ConfigChatBackend::RustCraft => Backend::RustCraft,
        };
        if let Some(url) = &config.agent.opencode_url {
            chat.opencode.server_url = url.clone();
        }
        let (chat_events, chat_receiver) = mpsc::unbounded_channel();

        let inner = Rc::new(Inner {
            ui,
            runtime,
            project: RefCell::new(None),
            permissions: RefCell::new(None),
            entries: RefCell::new(Vec::new()),
            tree: RefCell::new(TreeViewState::default()),
            documents: RefCell::new(DocumentSet::default()),
            cargo_task: RefCell::new(None),
            recents: RefCell::new(recents),
            recents_path,
            git: RefCell::new(None),
            watcher_timer: RefCell::new(None),
            theme: RefCell::new(theme),
            syntax: RefCell::new(syntax),
            theme_path,
            lsp: Arc::new(Mutex::new(None)),
            terminal: RefCell::new(None),
            terminal_generation: RefCell::new(0),
            terminal_size: RefCell::new((100, 28)),
            terminal_timer: RefCell::new(None),
            terminal_exited: std::cell::Cell::new(false),
            agent_changes: RefCell::new(BTreeSet::new()),
            agent_events: RefCell::new(None),
            mcp_task: RefCell::new(None),
            mcp_token: RefCell::new(String::new()),
            mcp_endpoint: RefCell::new(None),
            breakpoints: RefCell::new(BTreeSet::new()),
            plugins: RefCell::new(PluginHost::new()),
            native_plugins: RefCell::new(None),
            debug_client: RefCell::new(None),
            debug_task: RefCell::new(None),
            debug_thread: Arc::new(std::sync::atomic::AtomicI64::new(1)),
            selected_launch: RefCell::new(None),
            config: RefCell::new(config),
            config_path,
            chat: RefCell::new(chat),
            chat_events,
            chat_timer: RefCell::new(None),
            opencode_task: RefCell::new(None),
            native_engine: RefCell::new(None),
            permission_broker: RefCell::new(None),
            proposal_broker: RefCell::new(None),
        });
        inner.initialize();
        wire(&inner, chat_receiver);
        inner.apply_theme_to_ui();
    }
}

struct Inner {
    ui: Weak<App>,
    runtime: Handle,
    project: RefCell<Option<RustProject>>,
    permissions: RefCell<Option<Arc<PermissionManager>>>,
    entries: RefCell<Vec<rustcraft_project::FileEntry>>,
    tree: RefCell<TreeViewState>,
    documents: RefCell<DocumentSet>,
    cargo_task: RefCell<Option<JoinHandle<()>>>,
    recents: RefCell<RecentProjects>,
    recents_path: Option<PathBuf>,
    git: RefCell<Option<GitRepo>>,
    /// Repeating timer that detects external file changes.
    watcher_timer: RefCell<Option<slint::Timer>>,
    theme: RefCell<ThemeConfig>,
    syntax: RefCell<SyntaxPalette>,
    theme_path: PathBuf,
    /// Shared with async LSP tasks: the running language server, if any.
    lsp: Arc<Mutex<Option<LspHandle>>>,
    terminal: RefCell<Option<TerminalSession>>,
    terminal_generation: RefCell<u64>,
    terminal_size: RefCell<(u16, u16)>,
    terminal_timer: RefCell<Option<slint::Timer>>,
    terminal_exited: std::cell::Cell<bool>,
    /// Project-relative paths the AI agent changed this session.
    agent_changes: RefCell<BTreeSet<String>>,
    /// Broadcast sender shared by the native agent and the MCP endpoint.
    agent_events: RefCell<Option<broadcast::Sender<IdeEvent>>>,
    /// Running in-IDE MCP HTTP endpoint; aborted to stop it.
    mcp_task: RefCell<Option<JoinHandle<()>>>,
    /// Bearer token required by the MCP endpoint.
    mcp_token: RefCell<String>,
    /// Endpoint shown in the UI while the server runs.
    mcp_endpoint: RefCell<Option<String>>,
    /// Breakpoints as (document path, 0-based line).
    breakpoints: RefCell<BTreeSet<(PathBuf, i32)>>,
    /// Registered plugins and their contributed tools.
    plugins: RefCell<PluginHost>,
    /// Native RCPL plugin host (libraries, lifecycle).
    native_plugins: RefCell<Option<rustcraft_plugin::NativePluginHost>>,
    /// Running debug adapter, if any.
    debug_client: RefCell<Option<Arc<DebugClient>>>,
    /// Task streaming adapter events into the Debug tab.
    debug_task: RefCell<Option<JoinHandle<()>>>,
    /// Thread of the last stop, shared with the event task.
    debug_thread: Arc<std::sync::atomic::AtomicI64>,
    /// Name of the selected run configuration.
    selected_launch: RefCell<Option<String>>,
    /// User configuration (permissions, providers, chat backend).
    config: RefCell<RustCraftConfig>,
    config_path: Option<PathBuf>,
    /// AI assistant state shared by both backends.
    chat: RefCell<ChatState>,
    /// Sender cloned by background chat tasks; polled by `chat_timer`.
    chat_events: mpsc::UnboundedSender<ChatEvent>,
    chat_timer: RefCell<Option<slint::Timer>>,
    /// Running OpenCode event-stream task, aborted on reconnect.
    opencode_task: RefCell<Option<JoinHandle<()>>>,
    native_engine: RefCell<Option<Arc<AgentEngine>>>,
    permission_broker: RefCell<Option<Arc<PermissionBroker>>>,
    proposal_broker: RefCell<Option<Arc<ProposalBroker>>>,
}

/// Language server plus the channel feeding its diagnostics worker.
struct LspHandle {
    client: LspClient,
    diagnostics: mpsc::UnboundedSender<PathBuf>,
}

fn wire(inner: &Rc<Inner>, mut chat_receiver: mpsc::UnboundedReceiver<ChatEvent>) {
    let Some(ui) = inner.ui.upgrade() else {
        return;
    };

    let this = inner.clone();
    ui.on_menu_toggled(move |index| this.toggle_menu(index));

    let this = inner.clone();
    ui.on_menu_action(move |action| this.dispatch_menu_action(action.as_str()));

    let this = inner.clone();
    ui.on_menu_shortcut(move |action| this.dispatch_menu_action(action.as_str()));

    let this = inner.clone();
    ui.on_entry_activated(move |path, is_dir| this.activate_entry(path.as_str(), is_dir));

    let this = inner.clone();
    ui.on_tab_selected(move |index| this.select_tab(index));

    let this = inner.clone();
    ui.on_tab_closed(move |index| this.close_tab(index));

    let this = inner.clone();
    ui.on_editor_command(move |command, text, extend| {
        this.handle_editor_command(command, text.as_str(), extend)
    });

    let this = inner.clone();
    ui.on_pointer_pressed(move |x, y, char_width, line_height, mode| {
        this.handle_pointer_pressed(x, y, char_width, line_height, mode)
    });

    let this = inner.clone();
    ui.on_find_next_requested(move || this.find_move(true));

    let this = inner.clone();
    ui.on_find_prev_requested(move || this.find_move(false));

    let this = inner.clone();
    ui.on_find_replace_requested(move || this.find_replace());

    let this = inner.clone();
    ui.on_find_replace_all_requested(move || this.find_replace_all());

    let this = inner.clone();
    ui.on_find_close_requested(move || this.update_ui(|ui| ui.set_find_visible(false)));

    let this = inner.clone();
    ui.on_find_query_changed(move |_text| this.update_find_info());

    let this = inner.clone();
    ui.on_completion_accepted(move |index| this.accept_completion(index));

    let this = inner.clone();
    ui.on_docs_close_requested(move || this.update_ui(|ui| ui.set_docs_visible(false)));

    let this = inner.clone();
    ui.on_lsp_navigate(move |file, line, column| this.open_problem(file.as_str(), line, column));

    let this = inner.clone();
    ui.on_lsp_ready(move |ok, message| this.on_lsp_ready(ok, message.as_str()));

    let this = inner.clone();
    ui.on_toolchain_close_requested(move || this.update_ui(|ui| ui.set_toolchain_visible(false)));

    let this = inner.clone();
    ui.on_toolchain_refresh_requested(move || this.refresh_toolchain_ui());

    let this = inner.clone();
    ui.on_toolchain_default_requested(move || this.toolchain_default());

    let this = inner.clone();
    ui.on_toolchain_install_requested(move |channel| this.toolchain_install(channel.as_str()));

    let this = inner.clone();
    ui.on_toolchain_target_add_requested(move |target| this.toolchain_target_add(target.as_str()));

    let this = inner.clone();
    ui.on_toolchain_target_remove_requested(move |target| {
        this.toolchain_target_remove(target.as_str())
    });

    let this = inner.clone();
    ui.on_toolchain_pin_requested(move |channel| this.toolchain_pin(channel.as_str()));

    let this = inner.clone();
    ui.on_toolchain_build_target_requested(move |target| {
        this.toolchain_set_build_target(Some(target.as_str()))
    });

    let this = inner.clone();
    ui.on_toolchain_build_target_clear_requested(move || this.toolchain_set_build_target(None));

    let this = inner.clone();
    ui.on_terminal_key(move |key, text, control, _shift, _alt| {
        this.terminal_input(key, text.as_str(), control)
    });

    let this = inner.clone();
    ui.on_terminal_resized(move |columns, rows| this.terminal_resized(columns, rows));

    let this = inner.clone();
    ui.on_save_requested(move || this.save_active());

    let this = inner.clone();
    ui.on_build_requested(move || this.start_cargo(CargoSubcommand::Build));

    let this = inner.clone();
    ui.on_check_requested(move || this.start_cargo(CargoSubcommand::Check));

    let this = inner.clone();
    ui.on_clippy_requested(move || this.start_cargo(CargoSubcommand::Clippy));

    let this = inner.clone();
    ui.on_test_requested(move || this.start_cargo(CargoSubcommand::Test));

    let this = inner.clone();
    ui.on_run_requested(move || this.start_cargo(CargoSubcommand::Run));

    let this = inner.clone();
    ui.on_stop_requested(move || this.stop_cargo());

    let this = inner.clone();
    ui.on_format_requested(move || this.start_cargo(CargoSubcommand::Fmt));

    let this = inner.clone();
    ui.on_problem_activated(move |file, line, column| {
        this.open_problem(file.as_str(), line, column)
    });

    let this = inner.clone();
    ui.on_problems_changed(move || this.refresh_code_view());

    let this = inner.clone();
    ui.on_open_project_requested(move || this.open_project_dialog());

    let this = inner.clone();
    ui.on_refresh_requested(move || this.rescan_tree());

    let this = inner.clone();
    ui.on_bottom_tab_selected(move |index| this.bottom_tab_selected(index));

    let this = inner.clone();
    ui.on_bottom_close_requested(move || {
        this.update_ui(|ui| ui.set_bottom_visible(false));
    });

    let this = inner.clone();
    ui.on_chat_send(move |text| this.send_chat(text.to_string()));

    let this = inner.clone();
    ui.on_chat_backend_changed(move |name| this.select_backend_by_name(name.as_str()));

    let this = inner.clone();
    ui.on_chat_model_changed(move |label| this.select_chat_model_by_label(label.as_str()));

    let this = inner.clone();
    ui.on_chat_settings_requested(move || {
        // The settings tab hosts the OpenCode connection and model info.
        this.update_ui(|ui| ui.set_chat_tab(2));
    });

    let this = inner.clone();
    ui.on_chat_reconnect_requested(move || this.connect_opencode());

    let this = inner.clone();
    ui.on_chat_permission_replied(move |choice| this.resolve_chat_permission(choice));

    let this = inner.clone();
    ui.on_chat_stop_requested(move || this.stop_chat());

    let this = inner.clone();
    ui.on_opencode_url_edited(move |url| this.set_opencode_url(url.to_string()));

    let this = inner.clone();
    ui.on_chat_api_key_saved(move |key| this.save_native_api_key(key.to_string()));

    let this = inner.clone();
    ui.on_chat_mcp_toggle_requested(move || this.toggle_mcp_server());

    let this = inner.clone();
    ui.on_chat_workspace_toggle_requested(move || this.toggle_workspace());

    let this = inner.clone();
    ui.on_debug_start_requested(move || this.start_debugging());

    let this = inner.clone();
    ui.on_debug_stop_requested(move || this.stop_debugging());

    let this = inner.clone();
    ui.on_debug_continue_requested(move || this.debug_resume("continue"));

    let this = inner.clone();
    ui.on_debug_pause_requested(move || this.debug_resume("pause"));

    let this = inner.clone();
    ui.on_debug_next_requested(move || this.debug_resume("next"));

    let this = inner.clone();
    ui.on_debug_step_in_requested(move || this.debug_resume("stepIn"));

    let this = inner.clone();
    ui.on_debug_step_out_requested(move || this.debug_resume("stepOut"));

    let this = inner.clone();
    ui.on_debug_configuration_changed(move |name| {
        *this.selected_launch.borrow_mut() = Some(name.to_string());
    });

    let this = inner.clone();
    ui.on_home_new_project_requested(move || this.open_wizard());

    let this = inner.clone();
    ui.on_home_open_project_requested(move || this.open_project_dialog());

    let this = inner.clone();
    ui.on_home_import_github_requested(move || this.open_github_import());

    let this = inner.clone();
    ui.on_home_open_recent_requested(move |path| this.open_recent_path(path.as_str()));

    let this = inner.clone();
    ui.on_home_show_on_startup_changed(move |enabled| this.set_show_home(enabled));

    let this = inner.clone();
    ui.on_github_import_requested(move |url| this.import_github(url.to_string()));

    let this = inner.clone();
    ui.on_github_cancel_requested(move || this.update_ui(|ui| ui.set_github_visible(false)));

    let this = inner.clone();
    ui.on_github_cloned(move |path| this.open_project(Path::new(path.as_str())));

    let this = inner.clone();
    ui.on_about_close_requested(move || this.update_ui(|ui| ui.set_about_visible(false)));

    let this = inner.clone();
    ui.on_update_close_requested(move || this.update_ui(|ui| ui.set_update_visible(false)));

    let this = inner.clone();
    ui.on_update_recheck_requested(move || this.check_updates());

    let this = inner.clone();
    ui.on_update_install_requested(move || this.install_update());

    let ui_weak = inner.ui.clone();
    ui.on_update_releases_requested(move || {
        if let Some(ui) = ui_weak.upgrade() {
            let url = ui.get_update_url();
            if !url.is_empty() {
                let _ = webbrowser::open(url.as_str());
            }
        }
    });

    let this = inner.clone();
    ui.on_plugin_manager_close_requested(move || {
        this.update_ui(|ui| ui.set_plugin_manager_visible(false))
    });

    let this = inner.clone();
    ui.on_plugin_reload_requested(move || {
        this.sync_plugins_ui();
        this.reload_native_plugins();
    });

    let this = inner.clone();
    ui.on_plugin_install_requested(move || this.install_plugin());

    let this = inner.clone();
    ui.on_plugin_marketplace_requested(move || {
        if let Err(err) = webbrowser::open("https://rustcraft-marketplace.fly.dev/browse") {
            this.set_status(&format!("Cannot open the RustCraft Marketplace: {err}"));
        }
    });

    let this = inner.clone();
    ui.on_plugin_toggle_requested(move |id, enable| this.toggle_plugin(id.as_str(), enable));

    let this = inner.clone();
    ui.on_plugin_remove_requested(move |id| this.remove_plugin(id.as_str()));

    let this = inner.clone();
    ui.on_wizard_create_requested(move |name, parent, category, engine_arch| {
        this.create_project_from_wizard(name.as_str(), parent.as_str(), category, engine_arch)
    });

    let this = inner.clone();
    ui.on_wizard_cancel_requested(move || {
        this.update_ui(|ui| ui.set_wizard_visible(false));
    });

    let this = inner.clone();
    ui.on_wizard_browse_requested(move |parent| {
        let mut dialog = rfd::FileDialog::new().set_title("Choose project location");
        if !parent.is_empty() {
            dialog = dialog.set_directory(parent.as_str());
        }
        if let Some(folder) = dialog.pick_folder() {
            let folder = folder.to_string_lossy().into_owned();
            this.update_ui(move |ui| ui.set_wizard_parent(folder.into()));
        }
    });

    let this = inner.clone();
    ui.on_wizard_category_changed(move |index| this.update_wizard_preview(Some(index), None));

    let this = inner.clone();
    ui.on_wizard_engine_arch_changed(move |index| this.update_wizard_preview(None, Some(index)));

    let this = inner.clone();
    ui.on_git_refresh_requested(move || this.refresh_git());

    let this = inner.clone();
    ui.on_git_view_selected(move |_index| this.refresh_git());

    let this = inner.clone();
    ui.on_git_file_selected(move |path, staged| this.git_select_file(path.as_str(), staged));

    let this = inner.clone();
    ui.on_git_stage_requested(move |path| this.git_stage(path.as_str()));

    let this = inner.clone();
    ui.on_git_unstage_requested(move |path| this.git_unstage(path.as_str()));

    let this = inner.clone();
    ui.on_git_stage_all_requested(move || this.git_stage_all());

    let this = inner.clone();
    ui.on_git_unstage_all_requested(move || this.git_unstage_all());

    let this = inner.clone();
    ui.on_git_commit_requested(move |message| this.git_commit(message.as_str()));

    let this = inner.clone();
    ui.on_git_pull_requested(move || this.git_remote("pull"));

    let this = inner.clone();
    ui.on_git_push_requested(move || this.git_remote("push"));

    let this = inner.clone();
    ui.on_git_checkout_requested(move |branch| this.git_checkout(branch.as_str()));

    // Poll open documents for external changes (cheap stat calls, UI thread).
    let weak = Rc::downgrade(inner);
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_secs(2),
        move || {
            if let Some(inner) = weak.upgrade() {
                inner.check_external_changes();
            }
        },
    );
    *inner.watcher_timer.borrow_mut() = Some(timer);

    // Poll the terminal screen for new output (~16 fps while it changes).
    let weak = Rc::downgrade(inner);
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(60),
        move || {
            if let Some(inner) = weak.upgrade() {
                inner.poll_terminal();
            }
        },
    );
    *inner.terminal_timer.borrow_mut() = Some(timer);

    // Drain chat events produced by background AI tasks (UI thread only).
    let weak = Rc::downgrade(inner);
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(50),
        move || {
            if let Some(inner) = weak.upgrade() {
                let mut changed = false;
                while let Ok(event) = chat_receiver.try_recv() {
                    changed |= inner.chat.borrow_mut().apply(event);
                }
                if changed {
                    inner.refresh_chat_ui();
                }
            }
        },
    );
    *inner.chat_timer.borrow_mut() = Some(timer);
}

impl Inner {
    fn initialize(&self) {
        self.update_ui(|ui| {
            ui.set_entries(ModelRc::new(VecModel::from(Vec::<ExplorerEntry>::new())));
            ui.set_tabs(ModelRc::new(VecModel::from(Vec::<EditorTab>::new())));
            ui.set_problems(ModelRc::new(VecModel::from(Vec::<DiagnosticItem>::new())));
            ui.set_chat(ModelRc::new(VecModel::from(Vec::<ChatMessage>::new())));
            ui.set_menu_items(ModelRc::new(VecModel::from(Vec::<MenuItemData>::new())));
            ui.set_about_version(env!("CARGO_PKG_VERSION").into());
        });
        self.initialize_wizard();
        self.refresh_chat_ui();
        if self.config.borrow().ui.show_home {
            self.show_home();
        }
        self.open_initial_project();
    }

    fn initialize_wizard(&self) {
        let categories: Vec<CategoryInfo> = ProjectCategory::ALL
            .iter()
            .map(|category| CategoryInfo {
                label: category.label().into(),
                description: category.description().into(),
                has_engine_arch: category.supports_engine_arch(),
            })
            .collect();
        let archs: Vec<slint::SharedString> = EngineArch::ALL
            .iter()
            .map(|arch| arch.label().into())
            .collect();
        self.update_ui(move |ui| {
            ui.set_wizard_categories(ModelRc::new(VecModel::from(categories)));
            ui.set_wizard_engine_archs(ModelRc::new(VecModel::from(archs)));
        });
    }

    fn open_initial_project(&self) {
        let cwd = std::env::current_dir().unwrap_or_default();
        if RustProject::open(&cwd).is_ok() {
            self.open_project(&cwd);
        } else {
            self.set_status("Open a Rust project to begin");
        }
    }

    fn open_wizard(&self) {
        let parent = match self.project.borrow().as_ref() {
            Some(project) => project
                .root()
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| project.root().to_path_buf()),
            None => std::env::current_dir().unwrap_or_default(),
        };
        let parent_text = parent.to_string_lossy().into_owned();
        self.update_ui(move |ui| {
            ui.set_wizard_name("".into());
            ui.set_wizard_parent(parent_text.into());
            ui.set_wizard_category(0);
            ui.set_wizard_engine_arch(0);
            ui.set_wizard_error("".into());
            ui.set_wizard_visible(true);
        });
        self.update_wizard_preview(Some(0), Some(0));
    }

    fn update_wizard_preview(&self, category: Option<i32>, engine_arch: Option<i32>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let category_index = category.unwrap_or_else(|| ui.get_wizard_category());
        let arch_index = engine_arch.unwrap_or_else(|| ui.get_wizard_engine_arch());
        drop(ui);

        let category = ProjectCategory::ALL
            .get(category_index.max(0) as usize)
            .copied()
            .unwrap_or(ProjectCategory::Cli);
        let arch = EngineArch::ALL
            .get(arch_index.max(0) as usize)
            .copied()
            .unwrap_or_default();
        let files: Vec<slint::SharedString> = template_preview(category, arch)
            .unwrap_or_default()
            .iter()
            .map(|file| file.as_str().into())
            .collect();
        let show_engine = category.supports_engine_arch();
        self.update_ui(move |ui| {
            ui.set_wizard_show_engine_arch(show_engine);
            ui.set_wizard_preview_files(ModelRc::new(VecModel::from(files)));
        });
    }

    fn create_project_from_wizard(
        &self,
        name: &str,
        parent: &str,
        category: i32,
        engine_arch: i32,
    ) {
        let Some(category) = ProjectCategory::ALL.get(category.max(0) as usize).copied() else {
            self.set_wizard_error("Unknown project category");
            return;
        };
        let name = name.trim();
        if name.is_empty() {
            self.set_wizard_error("Project name is required");
            return;
        }
        if parent.trim().is_empty() {
            self.set_wizard_error("Project location is required");
            return;
        }

        let mut request = CreateProjectRequest::new(PathBuf::from(parent), name, category);
        request.engine_arch = EngineArch::ALL
            .get(engine_arch.max(0) as usize)
            .copied()
            .unwrap_or_default();

        match create_project(&request) {
            Ok(root) => {
                self.update_ui(|ui| {
                    ui.set_wizard_visible(false);
                    ui.set_wizard_error("".into());
                });
                self.open_project(&root);
                self.set_status(&format!("Created project {}", root.display()));
            }
            Err(err) => self.set_wizard_error(&err.to_string()),
        }
    }

    fn set_wizard_error(&self, message: &str) {
        let message = message.to_string();
        self.update_ui(move |ui| ui.set_wizard_error(message.into()));
    }

    fn open_project_dialog(&self) {
        let mut dialog = rfd::FileDialog::new().set_title("Open Rust project");
        if let Some(root) = self
            .project
            .borrow()
            .as_ref()
            .map(|p| p.root().to_path_buf())
        {
            dialog = dialog.set_directory(root);
        }
        if let Some(folder) = dialog.pick_folder() {
            self.open_project(&folder);
        }
    }

    fn open_file_dialog(&self) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Open file")
            .add_filter("Rust source", &["rs"])
            .add_filter("All files", &["*"]);
        if let Some(root) = self
            .project
            .borrow()
            .as_ref()
            .map(|p| p.root().to_path_buf())
        {
            dialog = dialog.set_directory(root);
        }
        if let Some(file) = dialog.pick_file() {
            self.open_file(&file);
        }
    }

    fn open_project(&self, path: &Path) {
        let project = match RustProject::open(path) {
            Ok(project) => project,
            Err(err) => {
                self.set_status(&format!("Cannot open project: {err}"));
                return;
            }
        };
        let root = project.root().to_path_buf();
        let name = project.display_name();
        let entries = scan_file_tree(&root, 8000);

        self.hide_home();
        self.remember_project(&root, &name);
        *self.project.borrow_mut() = Some(project);
        *self.permissions.borrow_mut() = Some(Arc::new(PermissionManager::new(&root)));
        *self.git.borrow_mut() = GitRepo::open(&root).ok();
        *self.entries.borrow_mut() = entries;
        self.tree.borrow_mut().clear();
        self.documents.borrow_mut().clear();
        *self.terminal.borrow_mut() = None;
        *self.terminal_generation.borrow_mut() = 0;

        self.refresh_tree();
        self.refresh_documents();
        self.refresh_git();
        self.start_lsp(root.clone());

        self.update_ui(|ui| {
            ui.set_project_name(name.into());
            ui.set_project_path(root.to_string_lossy().into_owned().into());
        });
        self.set_status("Project opened");
        self.detect_toolchain(root);
        // A new project starts with fresh conversations; both backends are
        // reconnected against the new workspace root.
        {
            let mut chat = self.chat.borrow_mut();
            chat.opencode.session = None;
            chat.opencode.busy = false;
            chat.opencode_entries.clear();
            chat.native.history.clear();
            chat.native.busy = false;
            chat.permission = None;
            chat.pending_permissions.clear();
            chat.activity.clear();
        }
        self.agent_changes.borrow_mut().clear();
        if let Some(task) = self.mcp_task.borrow_mut().take() {
            task.abort();
        }
        *self.mcp_endpoint.borrow_mut() = None;
        self.setup_native_agent();
        self.connect_opencode();
        self.refresh_launch_configurations();
        self.reload_native_plugins();
    }

    fn detect_toolchain(&self, root: PathBuf) {
        let ui = self.ui.clone();
        self.runtime.spawn_blocking(move || {
            let report = toolchain::detect(Some(&root));
            let label = report
                .active
                .unwrap_or_else(|| "no toolchain detected".to_string());
            let _ = ui.upgrade_in_event_loop(move |ui| ui.set_toolchain_label(label.into()));
        });
    }

    fn remember_project(&self, root: &Path, name: &str) {
        {
            let mut recents = self.recents.borrow_mut();
            recents.record(root.to_path_buf(), name.to_string());
            if let Some(path) = &self.recents_path {
                if let Err(err) = recents.save(path) {
                    eprintln!("cannot save recent projects: {err}");
                }
            }
        }
        self.refresh_home_recents();
    }

    fn open_recent(&self, action: &str) {
        let index: usize = action
            .trim_start_matches("recent:")
            .parse()
            .unwrap_or(usize::MAX);
        let entry = self.recents.borrow().entries().get(index).cloned();
        match entry {
            Some(recent) => self.open_recent_path(&recent.path.to_string_lossy()),
            None => self.set_status("Unknown recent project"),
        }
    }

    fn refresh_git(&self) {
        let changes = self.agent_changes.borrow().clone();
        let snapshot = self
            .git
            .borrow()
            .as_ref()
            .map(|git| collect_git_snapshot(git, &changes));
        match snapshot {
            Some(snapshot) => self.update_ui(move |ui| apply_git_snapshot(ui, snapshot)),
            None => self.update_ui(apply_git_unavailable),
        }
    }

    fn git_select_file(&self, path: &str, staged: bool) {
        let diff = self
            .git
            .borrow()
            .as_ref()
            .and_then(|git| git.diff(staged, Some(Path::new(path))).ok())
            .unwrap_or_default();
        self.update_ui(move |ui| ui.set_git_diff(diff.into()));
    }

    fn with_git(&self, operation: impl FnOnce(&GitRepo) -> Result<(), rustcraft_git::GitError>) {
        let result = match self.git.borrow().as_ref() {
            Some(git) => operation(git),
            None => {
                self.set_status("No Git repository");
                return;
            }
        };
        match result {
            Ok(()) => self.refresh_git(),
            Err(err) => self.set_status(&format!("Git error: {err}")),
        }
    }

    fn git_stage(&self, path: &str) {
        self.with_git(|git| git.stage(path));
    }

    fn git_unstage(&self, path: &str) {
        self.with_git(|git| git.unstage(path));
    }

    fn git_stage_all(&self) {
        self.with_git(GitRepo::stage_all);
    }

    fn git_unstage_all(&self) {
        self.with_git(GitRepo::unstage_all);
    }

    fn git_checkout(&self, branch: &str) {
        self.with_git(|git| git.checkout(branch));
    }

    fn git_commit(&self, message: &str) {
        let message = message.trim().to_string();
        if message.is_empty() {
            return;
        }
        let result = match self.git.borrow().as_ref() {
            Some(git) => git.commit(&message),
            None => {
                self.set_status("No Git repository");
                return;
            }
        };
        match result {
            Ok(oid) => {
                self.update_ui(|ui| ui.set_git_message("".into()));
                self.refresh_git();
                let short = &oid[..oid.len().min(8)];
                self.set_status(&format!("Committed {short}"));
            }
            Err(err) => self.set_status(&format!("Commit failed: {err}")),
        }
    }

    /// Run a network Git operation (pull/push) off the UI thread, then refresh.
    fn git_remote(&self, action: &str) {
        let Some(workdir) = self
            .git
            .borrow()
            .as_ref()
            .map(|git| git.workdir().to_path_buf())
        else {
            self.set_status("No Git repository");
            return;
        };
        self.update_ui(|ui| ui.set_git_busy(true));
        let ui_weak = self.ui.clone();
        let action = action.to_string();
        let agent_changes = self.agent_changes.borrow().clone();
        self.runtime.spawn_blocking(move || {
            let result = match action.as_str() {
                "pull" => rustcraft_git::remote::run_git(&workdir, &["pull", "--ff-only"]),
                _ => rustcraft_git::remote::run_git(&workdir, &["push"]),
            };
            let line = match &result {
                Ok(_) => format!("git {action} succeeded"),
                Err(err) => format!("git {action} failed: {err}"),
            };
            let snapshot = GitRepo::open(&workdir)
                .ok()
                .map(|repo| collect_git_snapshot(&repo, &agent_changes));
            let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                ui.set_git_busy(false);
                ui.set_status_message(line.into());
                match snapshot {
                    Some(snapshot) => apply_git_snapshot(&ui, snapshot),
                    None => apply_git_unavailable(&ui),
                }
            });
        });
    }

    fn apply_theme_to_ui(&self) {
        let theme = self.theme.borrow().clone();
        self.update_ui(move |ui| apply_theme_colors(ui, &theme));
    }

    /// Re-read `theme.toml` and apply it live (View > Reload Theme).
    fn reload_theme(&self) {
        match ThemeConfig::load(&self.theme_path) {
            Ok(theme) => {
                let invalid = theme.invalid_colors();
                *self.syntax.borrow_mut() = SyntaxPalette::from_config(&theme);
                *self.theme.borrow_mut() = theme.clone();
                self.update_ui(move |ui| apply_theme_colors(ui, &theme));
                self.refresh_code_view();
                if invalid.is_empty() {
                    self.set_status(&format!(
                        "Theme reloaded from {}",
                        self.theme_path.display()
                    ));
                } else {
                    self.set_status(&format!(
                        "Theme reloaded; invalid colors: {}",
                        invalid.join(", ")
                    ));
                }
            }
            Err(err) => self.set_status(&format!("Cannot load theme: {err}")),
        }
    }

    fn open_bundle_dialog(&self) {
        let Some(file) = rfd::FileDialog::new()
            .set_title("Open RustCraft project bundle")
            .add_filter("RustCraft project", &[ARCHIVE_EXTENSION])
            .pick_file()
        else {
            return;
        };
        let Some(destination) = rfd::FileDialog::new()
            .set_title("Extract project to")
            .pick_folder()
        else {
            return;
        };
        match import_project(&file, &destination) {
            Ok(root) => self.open_project(&root),
            Err(err) => self.set_status(&format!("Cannot open bundle: {err}")),
        }
    }

    fn export_bundle_dialog(&self) {
        let Some(project) = self.project.borrow().clone() else {
            self.set_status("Open a Rust project first");
            return;
        };
        let default_name = format!("{}.{}", project.display_name(), ARCHIVE_EXTENSION);
        let Some(mut target) = rfd::FileDialog::new()
            .set_title("Export project bundle")
            .set_file_name(&default_name)
            .add_filter("RustCraft project", &[ARCHIVE_EXTENSION])
            .save_file()
        else {
            return;
        };
        if target.extension().is_none() {
            target.set_extension(ARCHIVE_EXTENSION);
        }
        match export_project(project.root(), &target) {
            Ok(_) => self.set_status(&format!("Exported {}", target.display())),
            Err(err) => self.set_status(&format!("Export failed: {err}")),
        }
    }

    fn rescan_tree(&self) {
        let Some(root) = self
            .project
            .borrow()
            .as_ref()
            .map(|p| p.root().to_path_buf())
        else {
            self.set_status("Open a Rust project first");
            return;
        };
        *self.entries.borrow_mut() = scan_file_tree(&root, 8000);
        self.refresh_tree();
        self.set_status("Project files refreshed");
    }

    fn refresh_tree(&self) {
        let entries = self.entries.borrow();
        let tree = self.tree.borrow();
        let visible = visible_entries(&entries, &tree.collapsed);
        let items: Vec<ExplorerEntry> = visible
            .iter()
            .map(|entry| ExplorerEntry {
                name: entry.name.clone().into(),
                path: entry.relative_path.clone().into(),
                depth: entry.depth as i32,
                is_dir: entry.is_dir,
                expanded: entry.is_dir && !tree.is_collapsed(&entry.relative_path),
                icon: explorer_icon(&entry.name, entry.is_dir).into(),
            })
            .collect();
        drop(entries);
        drop(tree);
        self.update_ui(move |ui| ui.set_entries(ModelRc::new(VecModel::from(items))));
    }

    fn activate_entry(&self, path: &str, is_dir: bool) {
        if is_dir {
            self.tree.borrow_mut().toggle(path);
            self.refresh_tree();
        } else {
            self.open_file(Path::new(path));
        }
    }

    fn open_file(&self, path: &Path) {
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            let root = self
                .project
                .borrow()
                .as_ref()
                .map(|p| p.root().to_path_buf());
            match root {
                Some(root) => root.join(path),
                None => {
                    self.set_status("Open a project first");
                    return;
                }
            }
        };

        match Document::load(&resolved) {
            Ok(document) => {
                self.documents.borrow_mut().open(document);
                self.refresh_documents();
                self.sync_active_document_opened();
            }
            Err(err) => self.set_status(&format!("Cannot open {}: {err}", resolved.display())),
        }
    }

    fn document_snapshot(&self) -> DocumentSnapshot {
        let root = self
            .project
            .borrow()
            .as_ref()
            .map(|p| p.root().to_path_buf());
        let documents = self.documents.borrow();

        let tabs = documents
            .documents()
            .iter()
            .map(|document| {
                (
                    document.title(),
                    document.path.to_string_lossy().into_owned(),
                    document.modified,
                )
            })
            .collect();
        let active = documents.active();
        let active_file = active
            .map(|document| display_path(root.as_deref(), &document.path))
            .unwrap_or_default();

        DocumentSnapshot {
            tabs,
            active_tab: documents.active_index() as i32,
            active_file,
            has_document: active.is_some(),
            modified: active.map(|document| document.modified).unwrap_or(false),
        }
    }

    fn refresh_documents(&self) {
        let snapshot = self.document_snapshot();
        self.update_ui(move |ui| apply_document_snapshot(ui, snapshot));
        self.refresh_code_view();
    }

    /// Update tabs and the modified flag without touching the editor text
    /// (which would move the cursor while typing).
    fn refresh_tab_strip(&self) {
        let documents = self.documents.borrow();
        let tabs: Vec<EditorTab> = documents
            .documents()
            .iter()
            .map(|document| EditorTab {
                title: document.title().into(),
                path: document.path.to_string_lossy().into_owned().into(),
                modified: document.modified,
            })
            .collect();
        let active_index = documents.active_index() as i32;
        let modified = documents.active().map(|d| d.modified).unwrap_or(false);
        drop(documents);

        self.update_ui(move |ui| {
            ui.set_tabs(ModelRc::new(VecModel::from(tabs)));
            ui.set_active_tab(active_index);
            ui.set_document_modified(modified);
        });
    }

    fn select_tab(&self, index: i32) {
        if index < 0 {
            return;
        }
        self.documents.borrow_mut().select(index as usize);
        self.refresh_documents();
    }

    fn close_tab(&self, index: i32) {
        if index < 0 {
            return;
        }
        let path = self
            .documents
            .borrow()
            .documents()
            .get(index as usize)
            .map(|document| document.path.clone());
        self.documents.borrow_mut().close(index as usize);
        if let (Some(path), Some((client, _))) = (path, self.lsp_handle()) {
            let _ = client.close_document(&path);
        }
        self.refresh_documents();
    }

    fn handle_editor_command(&self, command: EditorCommand, text: &str, extend: bool) {
        // The completion popup captures navigation keys while it is open.
        let completion_visible = self
            .ui
            .upgrade()
            .map(|ui| ui.get_completion_visible())
            .unwrap_or(false);
        if completion_visible {
            match command {
                EditorCommand::MoveUp => {
                    self.move_completion(-1);
                    return;
                }
                EditorCommand::MoveDown => {
                    self.move_completion(1);
                    return;
                }
                EditorCommand::InsertNewline => {
                    let index = self
                        .ui
                        .upgrade()
                        .map(|ui| ui.get_completion_selected())
                        .unwrap_or(0);
                    self.accept_completion(index);
                    return;
                }
                EditorCommand::Escape => {
                    self.update_ui(|ui| ui.set_completion_visible(false));
                    return;
                }
                _ => {}
            }
        }

        match command {
            EditorCommand::TriggerCompletion => {
                self.request_completion();
                return;
            }
            EditorCommand::GoToDefinition => {
                self.request_definition();
                return;
            }
            EditorCommand::FindReferences => {
                self.request_references();
                return;
            }
            EditorCommand::ShowDocumentation => {
                self.request_documentation();
                return;
            }
            EditorCommand::ToggleBreakpoint => {
                self.toggle_breakpoint();
                return;
            }
            EditorCommand::Find => {
                self.open_find();
                return;
            }
            EditorCommand::Escape => {
                let find_visible = self
                    .ui
                    .upgrade()
                    .map(|ui| ui.get_find_visible())
                    .unwrap_or(false);
                let docs_visible = self
                    .ui
                    .upgrade()
                    .map(|ui| ui.get_docs_visible())
                    .unwrap_or(false);
                if find_visible {
                    self.update_ui(|ui| ui.set_find_visible(false));
                } else if docs_visible {
                    self.update_ui(|ui| ui.set_docs_visible(false));
                } else {
                    {
                        let mut documents = self.documents.borrow_mut();
                        if let Some(document) = documents.active_mut() {
                            document.session.collapse_cursors();
                        }
                    }
                    self.refresh_code_view();
                }
                return;
            }
            EditorCommand::Copy | EditorCommand::Cut | EditorCommand::Paste => {
                self.handle_clipboard(command);
                return;
            }
            _ => {}
        }

        let is_edit = matches!(
            command,
            EditorCommand::Insert
                | EditorCommand::InsertNewline
                | EditorCommand::Tab
                | EditorCommand::Backspace
                | EditorCommand::DeleteForward
                | EditorCommand::Undo
                | EditorCommand::Redo
        );

        {
            let mut documents = self.documents.borrow_mut();
            let Some(document) = documents.active_mut() else {
                return;
            };
            let session = &mut document.session;
            match command {
                EditorCommand::Insert => session.insert_text(text),
                EditorCommand::InsertNewline => session.insert_newline(),
                EditorCommand::Tab => session.insert_text("    "),
                EditorCommand::Backspace => session.backspace(),
                EditorCommand::DeleteForward => session.delete_forward(),
                EditorCommand::MoveLeft => session.move_left(extend),
                EditorCommand::MoveRight => session.move_right(extend),
                EditorCommand::MoveUp => session.move_up(extend),
                EditorCommand::MoveDown => session.move_down(extend),
                EditorCommand::MoveHome => session.move_home(extend),
                EditorCommand::MoveEnd => session.move_end(extend),
                EditorCommand::PageUp => session.move_page(20, false, extend),
                EditorCommand::PageDown => session.move_page(20, true, extend),
                EditorCommand::DocumentStart => session.move_document_start(extend),
                EditorCommand::DocumentEnd => session.move_document_end(extend),
                EditorCommand::SelectAll => session.select_all(),
                EditorCommand::AddCursorBelow => session.add_cursor_vertical(true),
                EditorCommand::AddCursorAbove => session.add_cursor_vertical(false),
                EditorCommand::SelectNextOccurrence => session.select_next_occurrence(),
                EditorCommand::SelectAllOccurrences => session.select_all_occurrences(),
                EditorCommand::CollapseCursors => session.collapse_cursors(),
                EditorCommand::Undo => {
                    session.undo();
                }
                EditorCommand::Redo => {
                    session.redo();
                }
                _ => {}
            }
            if is_edit {
                document.modified = true;
            }
        }

        self.refresh_code_view();
        if is_edit {
            self.refresh_tab_strip();
            self.sync_active_document_changed();
        }
    }

    fn handle_pointer_pressed(&self, x: f32, y: f32, char_width: f32, line_height: f32, mode: i32) {
        if char_width <= 0.0 || line_height <= 0.0 {
            return;
        }
        let line = (y.max(0.0) / line_height) as usize;
        let column = ((x.max(0.0) - 8.0).max(0.0) / char_width) as usize;
        {
            let mut documents = self.documents.borrow_mut();
            let Some(document) = documents.active_mut() else {
                return;
            };
            let index = document.session.document().line_col_to_char(line, column);
            match mode {
                // 3 = double-click: select the word
                3 => document.session.select_word_at(index),
                // 2 = Alt+Click: add a cursor
                2 => document.session.add_cursor(index),
                // 1 = drag: extend the selection
                1 => document.session.move_to(index, true),
                _ => document.session.move_to(index, false),
            }
        }
        self.refresh_code_view();
    }

    fn handle_clipboard(&self, command: EditorCommand) {
        let selected: Vec<String> = self
            .documents
            .borrow()
            .active()
            .map(|document| document.session.selected_texts())
            .unwrap_or_default();
        match command {
            EditorCommand::Copy => {
                if selected.is_empty() {
                    self.set_status("Nothing selected");
                } else {
                    set_clipboard(&selected.join("\n"));
                }
            }
            EditorCommand::Cut => {
                if selected.is_empty() {
                    self.set_status("Nothing selected");
                } else {
                    set_clipboard(&selected.join("\n"));
                    self.apply_session(|session| {
                        session.delete_selection();
                    });
                }
            }
            EditorCommand::Paste => match get_clipboard() {
                Some(text) => self.apply_session(|session| session.insert_text(&text)),
                None => self.set_status("Clipboard is empty"),
            },
            _ => {}
        }
    }

    fn apply_session(&self, command: impl FnOnce(&mut EditorSession)) {
        {
            let mut documents = self.documents.borrow_mut();
            let Some(document) = documents.active_mut() else {
                return;
            };
            command(&mut document.session);
            document.modified = true;
        }
        self.refresh_code_view();
        self.refresh_tab_strip();
        self.sync_active_document_changed();
    }

    /// Start (or restart) rust-analyzer for the given project root.
    fn start_lsp(&self, root: PathBuf) {
        if let Ok(mut slot) = self.lsp.lock() {
            *slot = None;
        }
        let slot = self.lsp.clone();
        let ui_weak = self.ui.clone();
        let root_for_task = root.clone();
        self.runtime.spawn(async move {
            let outcome = async {
                let client = LspClient::start("rust-analyzer", &[], &root_for_task).await?;
                let init = client.initialize(&root_for_task).await?;
                let diagnostics = spawn_diagnostics_worker(
                    client.clone(),
                    ui_weak.clone(),
                    root_for_task.clone(),
                );
                *slot.lock().map_err(|_| LspError::Disconnected)? = Some(LspHandle {
                    client,
                    diagnostics,
                });
                Ok::<String, LspError>(init.server_name)
            }
            .await;

            let (ok, message) = match outcome {
                Ok(server) => (true, format!("{server} ready")),
                Err(err) => (false, format!("rust-analyzer unavailable: {err}")),
            };
            let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                ui.invoke_lsp_ready(ok, message.into());
            });
        });
    }

    fn on_lsp_ready(&self, ok: bool, message: &str) {
        self.set_status(message);
        if ok {
            self.sync_all_documents();
        }
    }

    fn lsp_handle(&self) -> Option<(LspClient, mpsc::UnboundedSender<PathBuf>)> {
        let guard = self.lsp.lock().ok()?;
        let handle = guard.as_ref()?;
        Some((handle.client.clone(), handle.diagnostics.clone()))
    }

    fn lsp_client(&self) -> Option<LspClient> {
        self.lsp_handle().map(|(client, _)| client)
    }

    fn request_diagnostics(&self, path: &Path) {
        if let Some((_, sender)) = self.lsp_handle() {
            let _ = sender.send(path.to_path_buf());
        }
    }

    fn sync_all_documents(&self) {
        let Some(client) = self.lsp_client() else {
            return;
        };
        let documents = self.documents.borrow();
        for document in documents.documents() {
            let _ = client.open_document(&document.path, &document.text());
            self.request_diagnostics(&document.path);
        }
    }

    fn sync_active_document_opened(&self) {
        let Some(client) = self.lsp_client() else {
            return;
        };
        if let Some(document) = self.documents.borrow().active() {
            let _ = client.open_document(&document.path, &document.text());
            self.request_diagnostics(&document.path);
        }
    }

    fn sync_active_document_changed(&self) {
        let Some(client) = self.lsp_client() else {
            return;
        };
        if let Some(document) = self.documents.borrow().active() {
            let _ = client.change_document(&document.path, &document.text());
            self.request_diagnostics(&document.path);
        }
    }

    fn sync_active_document_saved(&self) {
        let Some(client) = self.lsp_client() else {
            return;
        };
        if let Some(document) = self.documents.borrow().active() {
            let _ = client.save_document(&document.path);
            self.request_diagnostics(&document.path);
        }
    }

    /// Client, active path and caret position for an LSP request.
    fn lsp_context(&self) -> Option<(LspClient, PathBuf, usize, usize)> {
        let client = self.lsp_client()?;
        let documents = self.documents.borrow();
        let document = documents.active()?;
        let path = document.path.clone();
        let (line, column) = document.session.caret_line_col();
        Some((client, path, line, column))
    }

    fn request_completion(&self) {
        let Some((client, path, line, column)) = self.lsp_context() else {
            self.set_status("rust-analyzer is not running");
            return;
        };
        let ui_weak = self.ui.clone();
        self.runtime.spawn(async move {
            match client.completion(&path, line, column).await {
                Ok(items) => {
                    let data: Vec<CompletionItemData> = items
                        .into_iter()
                        .map(|item| {
                            let insert = item.insertion().unwrap_or_default().to_string();
                            CompletionItemData {
                                label: item.label.into(),
                                detail: item.detail.unwrap_or_default().into(),
                                insert: insert.into(),
                                kind: item.kind.unwrap_or(0),
                            }
                        })
                        .collect();
                    let has_items = !data.is_empty();
                    let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                        ui.set_completion_items(ModelRc::new(VecModel::from(data)));
                        ui.set_completion_selected(0);
                        ui.set_completion_visible(has_items);
                    });
                }
                Err(err) => {
                    let message = format!("Completion failed: {err}");
                    let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                        ui.set_status_message(message.into());
                    });
                }
            }
        });
    }

    fn move_completion(&self, delta: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let count = ui.get_completion_items().row_count() as i32;
        if count == 0 {
            return;
        }
        let next = (ui.get_completion_selected() + delta).clamp(0, count - 1);
        ui.set_completion_selected(next);
    }

    fn accept_completion(&self, index: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let insert = ui
            .get_completion_items()
            .row_data(index.max(0) as usize)
            .map(|item| item.insert.to_string());
        ui.set_completion_visible(false);
        if let Some(text) = insert {
            self.apply_session(|session| session.insert_text(&text));
        }
    }

    fn request_definition(&self) {
        let Some((client, path, line, column)) = self.lsp_context() else {
            self.set_status("rust-analyzer is not running");
            return;
        };
        let ui_weak = self.ui.clone();
        self.runtime.spawn(async move {
            match client.definition(&path, line, column).await {
                Ok(locations) if !locations.is_empty() => {
                    let location = locations[0].clone();
                    if let Some(target) = rustcraft_lsp::uri_to_path(&location.uri) {
                        let file = target.to_string_lossy().into_owned();
                        let line = location.range.start.line as i32 + 1;
                        let column = location.range.start.character as i32 + 1;
                        let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                            ui.invoke_lsp_navigate(file.into(), line, column);
                        });
                    }
                }
                Ok(_) => {
                    let _ = ui_weak.upgrade_in_event_loop(|ui| {
                        ui.set_status_message("No definition found".into());
                    });
                }
                Err(err) => {
                    let message = format!("Go to definition failed: {err}");
                    let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                        ui.set_status_message(message.into());
                    });
                }
            }
        });
    }

    fn request_references(&self) {
        let Some((client, path, line, column)) = self.lsp_context() else {
            self.set_status("rust-analyzer is not running");
            return;
        };
        let ui_weak = self.ui.clone();
        let root = self
            .project
            .borrow()
            .as_ref()
            .map(|p| p.root().to_path_buf());
        self.runtime.spawn(async move {
            match client.references(&path, line, column).await {
                Ok(locations) => {
                    let mut text = format!("{} reference(s)\n", locations.len());
                    for location in locations {
                        let file = rustcraft_lsp::uri_to_path(&location.uri)
                            .map(|target| {
                                root.as_deref()
                                    .and_then(|root| target.strip_prefix(root).ok())
                                    .map(|relative| relative.to_string_lossy().replace('\\', "/"))
                                    .unwrap_or_else(|| target.to_string_lossy().into_owned())
                            })
                            .unwrap_or_else(|| location.uri.clone());
                        text.push_str(&format!(
                            "{file}:{}:{}\n",
                            location.range.start.line + 1,
                            location.range.start.character + 1
                        ));
                    }
                    let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                        ui.set_output_text(text.into());
                        ui.set_bottom_visible(true);
                        ui.set_bottom_tab(0);
                    });
                }
                Err(err) => {
                    let message = format!("Find references failed: {err}");
                    let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                        ui.set_status_message(message.into());
                    });
                }
            }
        });
    }

    fn open_toolchains(&self) {
        let root = self
            .project
            .borrow()
            .as_ref()
            .map(|p| p.root().to_path_buf());
        let report = toolchain::detect(root.as_deref());
        let pin_channel = report
            .active
            .as_deref()
            .map(|active| {
                toolchain::ToolchainChannel::parse(active)
                    .label()
                    .to_string()
            })
            .unwrap_or_else(|| "stable".into());
        let project_target = root
            .as_deref()
            .and_then(toolchain::project_target)
            .unwrap_or_default();
        self.update_ui(move |ui| {
            ui.set_toolchain_visible(true);
            ui.set_toolchain_status("".into());
            ui.set_toolchain_pin_channel(pin_channel.into());
            apply_toolchain_report(ui, &report, &project_target);
        });
    }

    fn refresh_toolchain_ui(&self) {
        let root = self
            .project
            .borrow()
            .as_ref()
            .map(|p| p.root().to_path_buf());
        let report = toolchain::detect(root.as_deref());
        let project_target = root
            .as_deref()
            .and_then(toolchain::project_target)
            .unwrap_or_default();
        self.update_ui(move |ui| apply_toolchain_report(ui, &report, &project_target));
    }

    fn active_toolchain_name(&self) -> Option<String> {
        self.ui.upgrade().and_then(|ui| {
            let active = ui.get_toolchain_active().to_string();
            if active.is_empty() {
                None
            } else {
                Some(active)
            }
        })
    }

    /// Run a rustup operation off the UI thread, then refresh the dialog.
    fn toolchain_run(
        &self,
        description: String,
        operation: impl FnOnce() -> Result<String, toolchain::ToolchainError> + Send + 'static,
    ) {
        self.update_ui(move |ui| {
            ui.set_toolchain_busy(true);
            ui.set_toolchain_status(description.into());
        });
        let ui_weak = self.ui.clone();
        let root = self
            .project
            .borrow()
            .as_ref()
            .map(|p| p.root().to_path_buf());
        self.runtime.spawn_blocking(move || {
            let result = operation();
            let report = toolchain::detect(root.as_deref());
            let project_target = root
                .as_deref()
                .and_then(toolchain::project_target)
                .unwrap_or_default();
            let message = match result {
                Ok(output) => {
                    let last = output.lines().last().unwrap_or("").trim().to_string();
                    if last.is_empty() {
                        "Done".to_string()
                    } else {
                        last
                    }
                }
                Err(err) => format!("error: {err}"),
            };
            let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                ui.set_toolchain_busy(false);
                ui.set_toolchain_status(message.into());
                apply_toolchain_report(&ui, &report, &project_target);
            });
        });
    }

    fn toolchain_default(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let selected = ui.get_toolchain_selected().max(0) as usize;
        let Some(item) = ui.get_toolchain_items().row_data(selected) else {
            return;
        };
        let name = item.name.to_string();
        drop(ui);
        self.toolchain_run(
            format!("Setting default toolchain to {name}…"),
            move || toolchain::set_default_toolchain(&name),
        );
    }

    fn toolchain_install(&self, channel: &str) {
        let channel = channel.to_string();
        self.toolchain_run(format!("Installing {channel}…"), move || {
            toolchain::install_toolchain(&channel)
        });
    }

    fn toolchain_target_add(&self, target: &str) {
        let target = target.to_string();
        let active = self.active_toolchain_name();
        self.toolchain_run(format!("Adding target {target}…"), move || {
            toolchain::add_target(&target, active.as_deref())
        });
    }

    fn toolchain_target_remove(&self, target: &str) {
        let target = target.to_string();
        let active = self.active_toolchain_name();
        self.toolchain_run(format!("Removing target {target}…"), move || {
            toolchain::remove_target(&target, active.as_deref())
        });
    }

    fn toolchain_pin(&self, channel: &str) {
        let Some(root) = self
            .project
            .borrow()
            .as_ref()
            .map(|p| p.root().to_path_buf())
        else {
            self.set_status("Open a project first");
            return;
        };
        let channel = channel.to_string();
        self.toolchain_run(
            format!("Pinning {channel} for this project…"),
            move || {
                toolchain::pin_project_toolchain(&root, &channel)
                    .map(|path| format!("Updated {}", path.display()))
            },
        );
    }

    fn toolchain_set_build_target(&self, target: Option<&str>) {
        let Some(root) = self
            .project
            .borrow()
            .as_ref()
            .map(|p| p.root().to_path_buf())
        else {
            self.set_status("Open a project first");
            return;
        };
        let target = target.map(str::to_string);
        self.toolchain_run("Updating build target…".into(), move || {
            toolchain::set_project_target(&root, target.as_deref())
                .map(|path| format!("Updated {}", path.display()))
        });
    }

    fn open_find(&self) {
        self.update_ui(|ui| ui.set_find_visible(true));
        self.update_find_info();
    }

    /// Fetch rustdoc for the symbol at the caret and show it in the editor.
    fn request_documentation(&self) {
        let Some((client, path, line, column)) = self.lsp_context() else {
            self.set_status("rust-analyzer is not running");
            return;
        };
        let ui_weak = self.ui.clone();
        self.runtime.spawn(async move {
            match client.hover(&path, line, column).await {
                Ok(Some(text)) => {
                    let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                        ui.set_docs_text(text.into());
                        ui.set_docs_visible(true);
                    });
                }
                Ok(None) => {
                    let _ = ui_weak.upgrade_in_event_loop(|ui| {
                        ui.set_status_message("No documentation for this symbol".into());
                    });
                }
                Err(err) => {
                    let message = format!("Documentation lookup failed: {err}");
                    let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                        ui.set_status_message(message.into());
                    });
                }
            }
        });
    }

    /// Open the rustdoc HTML generated by `cargo doc` in the browser.
    fn open_documentation(&self) {
        let Some(project) = self.project.borrow().clone() else {
            self.set_status("Open a Rust project first");
            return;
        };
        let doc_root = project.root().join("target").join("doc");
        let crate_dir = project.display_name().replace('-', "_");
        let crate_index = doc_root.join(&crate_dir).join("index.html");
        let target = if crate_index.exists() {
            crate_index
        } else {
            doc_root.join("index.html")
        };
        if !target.exists() {
            self.set_status(
                "No generated documentation - run Tools > Generate Documentation first",
            );
            return;
        }
        let path_text = target.to_string_lossy().replace('\\', "/");
        let url = if path_text.starts_with('/') {
            format!("file://{path_text}")
        } else {
            format!("file:///{path_text}")
        };
        match webbrowser::open(&url) {
            Ok(()) => self.set_status(&format!("Opened {}", target.display())),
            Err(err) => self.set_status(&format!("Cannot open documentation: {err}")),
        }
    }

    fn find_options(&self) -> SearchOptions {
        let case_sensitive = self
            .ui
            .upgrade()
            .map(|ui| ui.get_find_case_sensitive())
            .unwrap_or(false);
        SearchOptions {
            case_sensitive,
            whole_word: false,
        }
    }

    fn current_find_query(&self) -> String {
        self.ui
            .upgrade()
            .map(|ui| ui.get_find_query().to_string())
            .unwrap_or_default()
    }

    fn update_find_info(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let query = ui.get_find_query().to_string();
        let options = SearchOptions {
            case_sensitive: ui.get_find_case_sensitive(),
            whole_word: false,
        };
        let count = self
            .documents
            .borrow()
            .active()
            .map(|document| document.session.document().find_all(&query, options).len())
            .unwrap_or(0);
        let info = if query.is_empty() {
            String::new()
        } else {
            format!("{count} match{}", if count == 1 { "" } else { "es" })
        };
        ui.set_find_info(info.into());
    }

    fn find_move(&self, forward: bool) {
        let query = self.current_find_query();
        if query.is_empty() {
            self.update_find_info();
            return;
        }
        let options = self.find_options();
        {
            let mut documents = self.documents.borrow_mut();
            let Some(document) = documents.active_mut() else {
                return;
            };
            let session = &mut document.session;
            let from = session.caret();
            let found = if forward {
                session.document().find_next(&query, options, from)
            } else {
                session.document().find_prev(&query, options, from)
            };
            if let Some(found) = found {
                session.select_range(found.start, found.end);
            }
        }
        self.refresh_code_view();
    }

    fn find_replace(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let query = ui.get_find_query().to_string();
        let replacement = ui.get_replace_query().to_string();
        let options = SearchOptions {
            case_sensitive: ui.get_find_case_sensitive(),
            whole_word: false,
        };
        drop(ui);
        if query.is_empty() {
            return;
        }
        {
            let mut documents = self.documents.borrow_mut();
            let Some(document) = documents.active_mut() else {
                return;
            };
            let session = &mut document.session;
            let selection_matches = session
                .selected_text()
                .map(|text| {
                    if options.case_sensitive {
                        text == query
                    } else {
                        text.eq_ignore_ascii_case(&query)
                    }
                })
                .unwrap_or(false);
            if selection_matches {
                session.insert_text(&replacement);
                document.modified = true;
            }
        }
        self.refresh_code_view();
        self.refresh_tab_strip();
        self.find_move(true);
    }

    fn find_replace_all(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let query = ui.get_find_query().to_string();
        let replacement = ui.get_replace_query().to_string();
        let options = SearchOptions {
            case_sensitive: ui.get_find_case_sensitive(),
            whole_word: false,
        };
        drop(ui);
        if query.is_empty() {
            return;
        }
        let count = {
            let mut documents = self.documents.borrow_mut();
            let Some(document) = documents.active_mut() else {
                return;
            };
            let count = document
                .session
                .document_mut()
                .replace_all(&query, &replacement, options);
            if count > 0 {
                document.modified = true;
            }
            count
        };
        self.refresh_code_view();
        self.refresh_tab_strip();
        self.update_find_info();
        self.set_status(&format!("Replaced {count} occurrence(s)"));
    }

    /// Rebuild the highlighted code models from the active document.
    fn refresh_code_view(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let documents = self.documents.borrow();
        let Some(document) = documents.active() else {
            drop(documents);
            ui.set_code_spans(ModelRc::new(VecModel::from(Vec::<CodeSpan>::new())));
            ui.set_code_selections(ModelRc::new(VecModel::from(Vec::<SelectionRect>::new())));
            ui.set_code_underlines(ModelRc::new(VecModel::from(Vec::<UnderlineRect>::new())));
            ui.set_code_carets(ModelRc::new(VecModel::from(Vec::<CaretPos>::new())));
            ui.set_code_line_numbers(ModelRc::new(VecModel::from(
                Vec::<slint::SharedString>::new(),
            )));
            ui.set_caret_line(0);
            ui.set_caret_column(0);
            ui.set_current_line(0);
            ui.set_max_column(0);
            ui.set_breakpoint_lines(ModelRc::new(VecModel::from(Vec::<i32>::new())));
            return;
        };

        let palette = self.syntax.borrow().clone();
        let session = &document.session;
        let spans: Vec<CodeSpan> = highlight_rust(&document.text())
            .into_iter()
            .map(|span| CodeSpan {
                text: span.text.into(),
                color: palette.color(span.kind),
                line: span.line as i32,
                column: span.column as i32,
            })
            .collect();
        let max_column = spans
            .iter()
            .map(|span| span.column as usize + span.text.chars().count())
            .max()
            .unwrap_or(0) as i32;
        let selections: Vec<SelectionRect> = session
            .selection_line_ranges()
            .into_iter()
            .map(|(line, start, end)| SelectionRect {
                line: line as i32,
                start_column: start as i32,
                end_column: end as i32,
            })
            .collect();
        let line_numbers: Vec<slint::SharedString> = (1..=session.document().len_lines())
            .map(|number| number.to_string().into())
            .collect();
        let underlines: Vec<UnderlineRect> = {
            let project_root = self
                .project
                .borrow()
                .as_ref()
                .map(|project| project.root().to_path_buf());
            ui.get_problems()
                .iter()
                .filter_map(|problem| {
                    if !problem_matches_path(
                        problem.file.as_str(),
                        &document.path,
                        project_root.as_deref(),
                    ) {
                        return None;
                    }
                    let line = (problem.line.max(1) - 1) as usize;
                    let column = (problem.column.max(1) - 1) as usize;
                    let line_chars: Vec<char> = session
                        .document()
                        .line(line)
                        .trim_end_matches(['\n', '\r'])
                        .chars()
                        .collect();
                    if column > line_chars.len() {
                        return None;
                    }
                    let mut end = column;
                    while end < line_chars.len()
                        && (line_chars[end].is_alphanumeric() || line_chars[end] == '_')
                    {
                        end += 1;
                    }
                    if end == column {
                        end = (column + 1).min(line_chars.len().max(column + 1));
                    }
                    Some(UnderlineRect {
                        line: line as i32,
                        start_column: column as i32,
                        end_column: end as i32,
                        severity: problem.severity,
                    })
                })
                .collect()
        };
        let (caret_line, caret_column) = session.caret_line_col();
        let breakpoint_lines: Vec<i32> = self
            .breakpoints
            .borrow()
            .iter()
            .filter(|(path, _)| *path == document.path)
            .map(|(_, line)| *line)
            .collect();
        let carets: Vec<CaretPos> = session
            .carets_line_col()
            .into_iter()
            .map(|(line, column)| CaretPos {
                line: line as i32,
                column: column as i32,
            })
            .collect();
        drop(documents);

        ui.set_code_spans(ModelRc::new(VecModel::from(spans)));
        ui.set_code_selections(ModelRc::new(VecModel::from(selections)));
        ui.set_code_underlines(ModelRc::new(VecModel::from(underlines)));
        ui.set_code_carets(ModelRc::new(VecModel::from(carets)));
        ui.set_code_line_numbers(ModelRc::new(VecModel::from(line_numbers)));
        ui.set_caret_line(caret_line as i32);
        ui.set_caret_column(caret_column as i32);
        ui.set_current_line(caret_line as i32);
        ui.set_max_column(max_column);
        ui.set_breakpoint_lines(ModelRc::new(VecModel::from(breakpoint_lines)));
    }

    fn save_active(&self) {
        let result = self.documents.borrow_mut().save_active();
        match result {
            Ok(Some(path)) => {
                self.refresh_tab_strip();
                self.refresh_git();
                self.sync_active_document_saved();
                self.set_status(&format!("Saved {}", path.display()));
            }
            Ok(None) => self.set_status("No file open"),
            Err(err) => self.set_status(&format!("Save failed: {err}")),
        }
    }

    fn undo_document(&self) {
        if self.documents.borrow_mut().undo_active() {
            self.refresh_code_view();
            self.refresh_tab_strip();
        }
    }

    fn redo_document(&self) {
        if self.documents.borrow_mut().redo_active() {
            self.refresh_code_view();
            self.refresh_tab_strip();
        }
    }

    fn reload_document(&self) {
        match self.documents.borrow_mut().reload_active() {
            Ok(Some(path)) => {
                self.refresh_code_view();
                self.refresh_tab_strip();
                self.set_status(&format!("Reloaded {}", path.display()));
            }
            Ok(None) => self.set_status("No file open"),
            Err(err) => self.set_status(&format!("Reload failed: {err}")),
        }
    }

    /// Called by the watcher timer: reload clean documents, flag conflicts.
    fn check_external_changes(&self) {
        let changes = self.documents.borrow_mut().check_external_changes();
        if changes.is_empty() {
            return;
        }
        if !changes.reloaded.is_empty() {
            self.refresh_code_view();
            self.refresh_tab_strip();
        }
        let mut parts = Vec::new();
        if !changes.reloaded.is_empty() {
            parts.push(format!(
                "reloaded {} file(s) changed on disk",
                changes.reloaded.len()
            ));
        }
        if !changes.conflicts.is_empty() {
            parts.push(format!(
                "{} file(s) changed on disk with unsaved edits",
                changes.conflicts.len()
            ));
        }
        if !changes.deleted.is_empty() {
            parts.push(format!("{} file(s) deleted on disk", changes.deleted.len()));
        }
        self.set_status(&format!("External change: {}", parts.join("; ")));
    }

    fn open_problem(&self, file: &str, line: i32, column: i32) {
        if file.is_empty() {
            self.set_status("This problem has no source location");
            return;
        }
        self.open_file(Path::new(file));
        {
            let mut documents = self.documents.borrow_mut();
            if let Some(document) = documents.active_mut() {
                let session = &mut document.session;
                let line_index = (line.max(1) - 1) as usize;
                let column_index = (column.max(1) - 1) as usize;
                let line_chars: Vec<char> = session
                    .document()
                    .line(line_index)
                    .trim_end_matches(['\n', '\r'])
                    .chars()
                    .collect();
                let mut end = column_index;
                while end < line_chars.len()
                    && (line_chars[end].is_alphanumeric() || line_chars[end] == '_')
                {
                    end += 1;
                }
                if end == column_index {
                    end = (column_index + 1).min(line_chars.len().max(column_index + 1));
                }
                let start = session
                    .document()
                    .line_col_to_char(line_index, column_index);
                let end = session.document().line_col_to_char(line_index, end);
                session.select_range(start, end);
            }
        }
        self.refresh_code_view();
        self.set_status(&format!("{file}:{line}"));
    }

    fn cargo_running(&self) -> bool {
        self.cargo_task
            .borrow()
            .as_ref()
            .map(|handle| !handle.is_finished())
            .unwrap_or(false)
    }

    fn start_cargo(&self, subcommand: CargoSubcommand) {
        let Some(root) = self
            .project
            .borrow()
            .as_ref()
            .map(|p| p.root().to_path_buf())
        else {
            self.set_status("Open a Rust project first");
            return;
        };
        if self.cargo_running() {
            self.set_status("A Cargo command is already running");
            return;
        }

        self.update_ui(|ui| {
            ui.set_cargo_running(true);
            ui.set_output_text("".into());
            ui.set_problems(ModelRc::new(VecModel::from(Vec::<DiagnosticItem>::new())));
            ui.set_test_output("".into());
            ui.set_test_summary("".into());
            ui.set_test_success(true);
            ui.set_bottom_visible(true);
            ui.set_bottom_tab(0);
        });

        let ui_weak = self.ui.clone();
        let chat_sender = self.chat_events.clone();
        let handle = self.runtime.spawn(async move {
            let runner = CargoRunner::new(&root);
            let request = CargoRequest::new(subcommand);

            let mut output = String::new();
            let mut test_output = String::new();
            let mut test_summary = rustcraft_cargo::TestSummary::default();
            let mut problems: Vec<DiagnosticItem> = Vec::new();
            let mut pending = 0usize;

            let result = runner
                .run(&request, |event| {
                    match event {
                        CargoEvent::Output { line, .. } => {
                            output.push_str(&line);
                            output.push('\n');
                            if subcommand == CargoSubcommand::Test {
                                rustcraft_cargo::test_results::update_summary(
                                    &mut test_summary,
                                    &line,
                                );
                                let trimmed = line.trim_start();
                                if trimmed.starts_with("test ")
                                    || trimmed.starts_with("running ")
                                    || trimmed.starts_with("test result:")
                                {
                                    test_output.push_str(&line);
                                    test_output.push('\n');
                                }
                            }
                        }
                        CargoEvent::Diagnostic(diagnostic) => {
                            problems.push(diagnostic_to_ui(&diagnostic));
                        }
                    }
                    pending += 1;
                    if pending >= 20 {
                        pending = 0;
                        push_snapshot(&ui_weak, &output, &problems, &test_output);
                    }
                })
                .await;

            push_snapshot(&ui_weak, &output, &problems, &test_output);

            let (message, has_problems) = match &result {
                Ok(outcome) if outcome.success => (
                    format!(
                        "{} succeeded in {:.1}s",
                        subcommand.as_str(),
                        outcome.duration.as_secs_f32()
                    ),
                    false,
                ),
                Ok(outcome) => (
                    format!(
                        "{} failed (exit {:?})",
                        subcommand.as_str(),
                        outcome.exit_code
                    ),
                    !problems.is_empty(),
                ),
                Err(err) => (
                    format!("{} could not run: {err}", subcommand.as_str()),
                    false,
                ),
            };

            let test_summary_line = test_summary.summary_line();
            let test_success = test_summary.is_success();
            let _ = chat_sender.send(ChatEvent::Activity {
                session_id: String::new(),
                line: format!("cargo {}: {}", subcommand.as_str(), message),
            });
            let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                ui.set_cargo_running(false);
                ui.set_status_message(message.into());
                if subcommand == CargoSubcommand::Test {
                    ui.set_test_summary(test_summary_line.into());
                    ui.set_test_success(test_success);
                    ui.set_bottom_tab(2);
                } else if has_problems {
                    ui.set_bottom_tab(1);
                }
            });
        });

        *self.cargo_task.borrow_mut() = Some(handle);
    }

    /// Run `cargo build --timings` and open the generated HTML report.
    fn build_timings(&self) {
        let Some(root) = self.project_root() else {
            self.set_status("Open a Rust project first");
            return;
        };
        if self.cargo_running() {
            self.set_status("A Cargo command is already running");
            return;
        }
        self.update_ui(|ui| {
            ui.set_cargo_running(true);
            ui.set_output_text("".into());
            ui.set_bottom_visible(true);
            ui.set_bottom_tab(0);
        });
        let ui_weak = self.ui.clone();
        let handle = self.runtime.spawn(async move {
            let runner = CargoRunner::new(&root);
            let request = CargoRequest::new(CargoSubcommand::Build).arg("--timings");
            let mut output = String::new();
            let result = runner
                .run(&request, |event| {
                    if let CargoEvent::Output { line, .. } = event {
                        output.push_str(&line);
                        output.push('\n');
                    }
                })
                .await;
            let message = match &result {
                Ok(_) => "Build timings ready".to_string(),
                Err(err) => format!("cargo build --timings failed: {err}"),
            };
            // The newest report wins; `--timings` keeps earlier ones around.
            let report = std::fs::read_dir(root.join("target").join("cargo-timings"))
                .ok()
                .into_iter()
                .flatten()
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "html"))
                .max_by_key(|path| path.metadata().and_then(|meta| meta.modified()).ok());
            let opened = report
                .as_ref()
                .map(|path| webbrowser::open(&path.to_string_lossy()).is_ok())
                .unwrap_or(false);
            let message = match (opened, report) {
                (true, Some(report)) => format!("{message}; opened {}", report.display()),
                _ => format!("{message}; no report was opened"),
            };
            let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                ui.set_cargo_running(false);
                ui.set_output_text(output.into());
                ui.set_status_message(message.into());
            });
        });
        *self.cargo_task.borrow_mut() = Some(handle);
    }

    fn stop_cargo(&self) {
        if let Some(handle) = self.cargo_task.borrow_mut().take() {
            handle.abort();
            self.update_ui(|ui| {
                ui.set_cargo_running(false);
                ui.set_status_message("Cargo command stopped".into());
            });
        }
    }

    fn toggle_menu(&self, index: i32) {
        let current = self.ui.upgrade().map(|ui| ui.get_open_menu()).unwrap_or(-1);
        let next = if current == index { -1 } else { index };
        let items = if next >= 0 {
            self.menu_items(next as usize)
        } else {
            Vec::new()
        };
        self.update_ui(move |ui| {
            ui.set_open_menu(next);
            ui.set_menu_items(ModelRc::new(VecModel::from(items)));
        });
    }

    fn menu_items(&self, index: usize) -> Vec<MenuItemData> {
        let has_document = !self.documents.borrow().is_empty();
        let has_project = self.project.borrow().is_some();
        let running = self.cargo_running();

        let item = |label: &str, shortcut: &str, action: &str, enabled: bool| MenuItemData {
            label: label.into(),
            shortcut: shortcut.into(),
            action: action.into(),
            enabled,
        };
        let separator = || MenuItemData {
            label: "-".into(),
            shortcut: "".into(),
            action: "".into(),
            enabled: false,
        };

        match index {
            0 => {
                let mut items = vec![
                    item("New Project…", "Ctrl+Shift+N", "new-project", true),
                    item("Open Project…", "Ctrl+Shift+O", "open-project", true),
                    item("Open Project Archive…", "Ctrl+Alt+O", "open-bundle", true),
                ];
                let recents = self.recents.borrow();
                for (index, recent) in recents.entries().iter().take(8).enumerate() {
                    items.push(item(
                        &format!("↻ {}", recent.name),
                        "",
                        &format!("recent:{index}"),
                        true,
                    ));
                }
                if !recents.is_empty() {
                    items.push(item("Clear Recent Projects", "", "clear-recents", true));
                }
                drop(recents);
                items.extend([
                    separator(),
                    item("Open File…", "Ctrl+O", "open-file", true),
                    separator(),
                    item(
                        "Export Project as .rcraft…",
                        "",
                        "export-bundle",
                        has_project,
                    ),
                    separator(),
                    item("Save", "Ctrl+S", "save", has_document),
                    item("Reload from Disk", "", "reload", has_document),
                    item("Close Tab", "Ctrl+W", "close-tab", has_document),
                    separator(),
                    item("Exit", "Alt+F4", "exit", true),
                ]);
                items
            }
            1 => vec![
                item("Undo", "Ctrl+Z", "undo", has_document),
                item("Redo", "Ctrl+Y", "redo", has_document),
                separator(),
                item("Find…", "Ctrl+F", "find", true),
                item("Replace…", "Ctrl+H", "replace", true),
                separator(),
                item("Completion", "Ctrl+Space", "completion", has_document),
                item("Go to Definition", "F12", "go-to-definition", has_document),
                item(
                    "Find References",
                    "Shift+F12",
                    "find-references",
                    has_document,
                ),
                item("Show Documentation", "Ctrl+Q", "show-docs", has_document),
                item("Toggle Breakpoint", "F9", "toggle-breakpoint", has_document),
            ],
            2 => vec![
                item("Toggle Explorer", "", "toggle-explorer", true),
                item("Toggle Bottom Panel", "", "toggle-bottom", true),
                item("Toggle AI Panel", "", "toggle-ai", true),
                item("Welcome", "", "welcome", true),
                separator(),
                item("Reload Theme", "", "reload-theme", true),
            ],
            3 => vec![
                item("Build", "Ctrl+B", "build", has_project && !running),
                item("Check", "", "check", has_project && !running),
                item("Test", "", "test", has_project && !running),
                item("Run", "F5", "run", has_project && !running),
                item("Bench", "", "bench", has_project && !running),
                item("Debug", "", "debug", has_project && !running),
                separator(),
                item("Clippy", "", "clippy", has_project && !running),
                item("Format", "", "format", has_project && !running),
                item("Check Formatting", "", "fmt-check", has_project && !running),
                item("Build Timings", "", "timings", has_project && !running),
                separator(),
                item("Stop", "", "stop", running),
            ],
            4 => vec![
                item("Terminal", "Ctrl+`", "terminal", true),
                item("Restart Terminal", "", "restart-terminal", true),
                item("Git", "", "git", has_project),
                item("Toolchains…", "", "toolchains", true),
                item("Plugins…", "", "plugins", true),
                item("Refresh Project Files", "Ctrl+R", "refresh-project", has_project),
                item("Generate Documentation", "", "generate-docs", has_project),
                item("Open Documentation", "", "open-docs", has_project),
            ],
            5 => vec![
                item("New Chat", "Ctrl+Alt+N", "new-chat", true),
                item("AI Workspace", "Ctrl+Alt+W", "ai-workspace", true),
                item("Manage Providers…", "", "manage-providers", true),
            ],
            _ => vec![
                item("Check for Updates…", "", "check-updates", true),
                item("About RustCraft", "", "about", true),
            ],
        }
    }

    /// Ask GitHub for the latest release and offer the matching installer.
    fn check_updates(&self) {
        self.set_status("Checking for updates…");
        let ui_weak = self.ui.clone();
        self.runtime.spawn(async move {
            let outcome = crate::updates::fetch_latest(&reqwest::Client::new()).await;
            let current = crate::updates::current_version().to_string();
            let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                ui.set_update_current_version(current.clone().into());
                match outcome {
                    Ok(release) => {
                        let newer = crate::updates::is_newer(&current, &release.version);
                        let asset =
                            crate::updates::pick_asset(&release, std::env::consts::OS).cloned();
                        ui.set_update_version(release.version.into());
                        ui.set_update_notes(release.notes.into());
                        ui.set_update_url(release.url.into());
                        ui.set_update_available(newer);
                        ui.set_update_can_install(newer && asset.is_some());
                        ui.set_update_asset_url(
                            asset.as_ref().map(|a| a.url.clone()).unwrap_or_default().into(),
                        );
                        ui.set_update_asset_name(
                            asset.as_ref().map(|a| a.name.clone()).unwrap_or_default().into(),
                        );
                        ui.set_update_installing(false);
                        ui.set_update_visible(true);
                    }
                    Err(err) => {
                        ui.set_status_message(format!("Update check failed: {err}").into())
                    }
                }
            });
        });
    }

    /// Download the matched installer and hand it to the operating system.
    fn install_update(&self) {
        let Some(ui) = self.ui.upgrade() else {
            return;
        };
        let name = ui.get_update_asset_name().to_string();
        let url = ui.get_update_asset_url().to_string();
        if name.is_empty() || url.is_empty() {
            self.set_status("No installer matches this platform; use Releases");
            return;
        }
        ui.set_update_installing(true);
        let ui_weak = self.ui.clone();
        self.runtime.spawn(async move {
            let asset = crate::updates::ReleaseAsset { name, url };
            let directory = std::env::temp_dir().join("rustcraft-update");
            let outcome =
                match crate::updates::download_asset(&reqwest::Client::new(), &asset, &directory)
                    .await
                {
                    Ok(path) => crate::updates::launch_installer(&path),
                    Err(err) => Err(err),
                };
            let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                ui.set_update_installing(false);
                match outcome {
                    Ok(()) => {
                        ui.set_update_visible(false);
                        ui.set_status_message(
                            "Installer started; finish it to update RustCraft".into(),
                        );
                    }
                    Err(err) => {
                        ui.set_status_message(format!("Update failed: {err}").into())
                    }
                }
            });
        });
    }

    fn dispatch_menu_action(&self, action: &str) {
        match action {
            "open-project" => self.open_project_dialog(),
            "open-file" => self.open_file_dialog(),
            "open-bundle" => self.open_bundle_dialog(),
            "export-bundle" => self.export_bundle_dialog(),
            "undo" => self.undo_document(),
            "redo" => self.redo_document(),
            "reload" => self.reload_document(),
            "find" | "replace" => self.open_find(),
            "completion" => self.request_completion(),
            "go-to-definition" => self.request_definition(),
            "find-references" => self.request_references(),
            "show-docs" => self.request_documentation(),
            "toggle-breakpoint" => self.toggle_breakpoint(),
            "generate-docs" => self.start_cargo(CargoSubcommand::Doc),
            "open-docs" => self.open_documentation(),
            "clear-recents" => {
                self.recents.borrow_mut().clear();
                if let Some(path) = &self.recents_path {
                    let _ = self.recents.borrow().save(path);
                }
                self.set_status("Recent projects cleared");
            }
            other if other.starts_with("recent:") => self.open_recent(other),
            "save" => self.save_active(),
            "close-tab" => {
                let index = self.documents.borrow().active_index();
                self.close_tab(index as i32);
            }
            "exit" => {
                let _ = slint::quit_event_loop();
            }
            "toggle-explorer" => {
                self.update_ui(|ui| ui.set_explorer_visible(!ui.get_explorer_visible()))
            }
            "toggle-bottom" => self.update_ui(|ui| ui.set_bottom_visible(!ui.get_bottom_visible())),
            "toggle-ai" => self.update_ui(|ui| ui.set_ai_visible(!ui.get_ai_visible())),
            "welcome" => self.show_home(),
            "reload-theme" => self.reload_theme(),
            "refresh-project" => self.rescan_tree(),
            "build" => self.start_cargo(CargoSubcommand::Build),
            "check" => self.start_cargo(CargoSubcommand::Check),
            "test" => self.start_cargo(CargoSubcommand::Test),
            "run" => self.start_cargo(CargoSubcommand::Run),
            "bench" => self.start_cargo(CargoSubcommand::Bench),
            "timings" => self.build_timings(),
            "debug" => self.start_debugging(),
            "clippy" => self.start_cargo(CargoSubcommand::Clippy),
            "format" => self.start_cargo(CargoSubcommand::Fmt),
            "fmt-check" => self.start_cargo(CargoSubcommand::FmtCheck),
            "stop" => self.stop_cargo(),
            "new-project" => self.open_wizard(),
            "new-chat" => self.new_chat(),
            "ai-workspace" => self.toggle_workspace(),
            "manage-providers" => self.update_ui(|ui| {
                ui.set_ai_visible(true);
                ui.set_chat_tab(2);
            }),
            "git" => {
                self.update_ui(|ui| {
                    ui.set_bottom_visible(true);
                    ui.set_bottom_tab(3);
                });
                self.refresh_git();
            }
            "toolchains" => self.open_toolchains(),
            "plugins" => self.open_plugin_manager(),
            "terminal" => {
                self.update_ui(|ui| {
                    ui.set_bottom_visible(true);
                    ui.set_bottom_tab(4);
                });
                self.ensure_terminal();
            }
            "restart-terminal" => {
                self.update_ui(|ui| {
                    ui.set_bottom_visible(true);
                    ui.set_bottom_tab(4);
                });
                self.restart_terminal();
            }
            "about" => self.update_ui(|ui| ui.set_about_visible(true)),
            "check-updates" => self.check_updates(),
            other => self.set_status(&format!("'{other}' is not available yet")),
        }
    }

    fn update_ui(&self, update: impl FnOnce(&App)) {
        if let Some(ui) = self.ui.upgrade() {
            update(&ui);
        }
    }

    fn set_status(&self, message: &str) {
        let message = message.to_string();
        self.update_ui(move |ui| ui.set_status_message(message.into()));
    }

    // ---- AI assistant ---------------------------------------------------

    /// Project directory shared by both AI backends.
    fn project_root(&self) -> Option<PathBuf> {
        self.project
            .borrow()
            .as_ref()
            .map(|project| project.root().to_path_buf())
    }

    /// Tools available to every agent: the built-in set plus plugin tools.
    fn tool_registry(&self) -> ToolRegistry {
        let mut registry = ToolRegistry::new();
        register_default_tools(&mut registry);
        for tool in self.plugins.borrow().tools().list() {
            registry.register(tool);
        }
        registry
    }

    // ---- Plugin manager --------------------------------------------------

    /// Directory holding installed `.rcpx` packages.
    fn plugins_dir(&self) -> PathBuf {
        RustCraftConfig::config_dir()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
            .join("plugins")
    }

    fn open_plugin_manager(&self) {
        self.sync_plugins_ui();
        self.update_ui(|ui| ui.set_plugin_manager_visible(true));
    }

    /// Re-scan the plugin directory and push it into the manager dialog.
    fn sync_plugins_ui(&self) {
        let directory = self.plugins_dir();
        let discovery = rustcraft_plugin::discover(&directory);
        let disabled = self.config.borrow().plugins.disabled.clone();
        let mut items: Vec<PluginItem> = discovery
            .packages
            .iter()
            .map(|package| PluginItem {
                id: package.manifest.id.clone().into(),
                name: package.manifest.name.clone().into(),
                version: package.manifest.plugin_version.clone().into(),
                path: package.path.display().to_string().into(),
                enabled: !disabled.contains(&package.manifest.id),
                status: "".into(),
            })
            .collect();
        for (path, reason) in &discovery.failures {
            items.push(PluginItem {
                id: "".into(),
                name: path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
                    .into(),
                version: "".into(),
                path: path.display().to_string().into(),
                enabled: false,
                status: reason.clone().into(),
            });
        }
        let count = discovery.packages.len();
        self.update_ui(move |ui| {
            ui.set_plugin_items(ModelRc::new(VecModel::from(items)));
            ui.set_plugin_status(
                format!("{count} plugin(s) installed; changes apply on reload").into(),
            );
        });
    }

    /// Copy a picked `.rcpx` file into the plugin directory.
    fn install_plugin(&self) {
        let Some(file) = rfd::FileDialog::new()
            .set_title("Install a RustCraft plugin")
            .add_filter("RustCraft plugin", &["rcpx"])
            .pick_file()
        else {
            return;
        };
        // Validate before copying so broken packages never land in the directory.
        if let Err(err) = rustcraft_plugin::package::read_manifest(&file) {
            self.set_status(&format!("Not a valid plugin package: {err}"));
            return;
        }
        let directory = self.plugins_dir();
        if let Err(err) = std::fs::create_dir_all(&directory) {
            self.set_status(&format!("Cannot create {}: {err}", directory.display()));
            return;
        }
        let destination = directory.join(file.file_name().unwrap_or_default());
        match std::fs::copy(&file, &destination) {
            Ok(_) => self.set_status(&format!("Installed {}", destination.display())),
            Err(err) => self.set_status(&format!("Cannot install the plugin: {err}")),
        }
        self.sync_plugins_ui();
        self.reload_native_plugins();
    }

    /// Enable or disable a plugin and persist the choice.
    fn toggle_plugin(&self, id: &str, enable: bool) {
        {
            let mut config = self.config.borrow_mut();
            config.plugins.disabled.retain(|candidate| candidate != id);
            if !enable {
                config.plugins.disabled.push(id.to_string());
            }
            if let Some(path) = &self.config_path {
                let _ = config.save(path);
            }
        }
        self.sync_plugins_ui();
        self.reload_native_plugins();
    }

    /// Delete an installed plugin package (and its extracted files).
    fn remove_plugin(&self, id: &str) {
        let directory = self.plugins_dir();
        let discovery = rustcraft_plugin::discover(&directory);
        let Some(package) = discovery
            .packages
            .into_iter()
            .find(|package| package.manifest.id == id)
        else {
            return;
        };
        let answer = rfd::MessageDialog::new()
            .set_title("Remove plugin")
            .set_description(format!(
                "Remove {} and its extracted files?",
                package.manifest.name
            ))
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        if !matches!(answer, rfd::MessageDialogResult::Yes) {
            return;
        }
        match std::fs::remove_file(&package.path) {
            Ok(()) => {
                let _ = std::fs::remove_dir_all(
                    directory
                        .join("installed")
                        .join(rustcraft_plugin::package::package_dir_name(id)),
                );
                self.set_status(&format!("Removed {}", package.manifest.name));
            }
            Err(err) => self.set_status(&format!("Cannot remove the plugin: {err}")),
        }
        self.sync_plugins_ui();
        self.reload_native_plugins();
    }

    /// Load the enabled native plugins into the RCPL host, replacing the
    /// previous host after shutting it down.
    fn reload_native_plugins(&self) {
        if let Some(mut host) = self.native_plugins.borrow_mut().take() {
            host.shutdown();
        }
        let Some(events) = self.agent_events.borrow().clone() else {
            return;
        };
        let Some(permissions) = self.permissions.borrow().clone() else {
            return;
        };
        let directory = self.plugins_dir();
        let install_root = directory.join("installed");
        let discovery = rustcraft_plugin::discover(&directory);
        let disabled = self.config.borrow().plugins.disabled.clone();
        let mut host = rustcraft_plugin::NativePluginHost::new(events);
        let mut loaded = 0usize;
        for package in discovery.packages {
            if disabled.contains(&package.manifest.id) {
                continue;
            }
            // Re-extract: the previous host shut down its libraries above.
            let _ = std::fs::remove_dir_all(install_root.join(
                rustcraft_plugin::package::package_dir_name(&package.manifest.id),
            ));
            let outcome = host
                .register_package(&package.path, &install_root)
                .and_then(|id| host.activate_with_policy(&id, &permissions));
            match outcome {
                Ok(_) => loaded += 1,
                Err(err) => self.set_status(&format!("Plugin {}: {err}", package.manifest.name)),
            }
        }
        *self.native_plugins.borrow_mut() = Some(host);
        if loaded > 0 {
            self.set_status(&format!("{loaded} plugin(s) loaded"));
        }
    }

    /// Toggle the dedicated AI workspace (assistant fills the window).
    fn toggle_workspace(&self) {
        self.update_ui(|ui| ui.set_ai_workspace(!ui.get_ai_workspace()));
    }

    /// Start or stop the MCP endpoint external agents connect to.
    fn toggle_mcp_server(&self) {
        if self.mcp_task.borrow_mut().take().is_some() {
            *self.mcp_endpoint.borrow_mut() = None;
            self.set_status("MCP endpoint stopped");
            self.refresh_chat_ui();
            return;
        }
        let Some(root) = self.project_root() else {
            self.set_status("Open a project first");
            return;
        };
        let Some(events) = self.agent_events.borrow().clone() else {
            self.set_status("AI services are not ready yet");
            return;
        };
        let Some(proposals) = self.proposal_broker.borrow().clone() else {
            self.set_status("AI services are not ready yet");
            return;
        };
        let permissions = self
            .permissions
            .borrow()
            .clone()
            .unwrap_or_else(|| Arc::new(PermissionManager::new(&root)));

        // Bind on the UI thread so a busy port is reported immediately.
        let listener = match std::net::TcpListener::bind(("127.0.0.1", MCP_PORT)) {
            Ok(listener) => listener,
            Err(err) => {
                self.set_status(&format!("Cannot start the MCP endpoint: {err}"));
                return;
            }
        };
        let _ = listener.set_nonblocking(true);

        let registry = self.tool_registry();
        let context = ToolContext::new(&root, permissions, events).with_proposals(proposals);
        let server = Arc::new(McpServer::with_context(registry, context));
        let token = generate_token();
        *self.mcp_token.borrow_mut() = token.clone();
        let endpoint = format!("http://127.0.0.1:{MCP_PORT}/mcp");
        *self.mcp_endpoint.borrow_mut() = Some(endpoint.clone());

        let sender = self.chat_events.clone();
        let handle = self.runtime.spawn(async move {
            let listener = match tokio::net::TcpListener::from_std(listener) {
                Ok(listener) => listener,
                Err(err) => {
                    let _ =
                        sender.send(ChatEvent::Error(format!("MCP endpoint unavailable: {err}")));
                    return;
                }
            };
            let _ = rustcraft_mcp::serve_http(server, listener, token).await;
        });
        *self.mcp_task.borrow_mut() = Some(handle);
        self.set_status(&format!("MCP endpoint started on {endpoint}"));
        self.refresh_chat_ui();
    }

    // ---- Home screen ----------------------------------------------------

    /// Show the home screen with a fresh recent list.
    fn show_home(&self) {
        self.refresh_home_recents();
        let show_on_startup = self.config.borrow().ui.show_home;
        self.update_ui(move |ui| {
            ui.set_home_show_on_startup(show_on_startup);
            ui.set_home_visible(true);
        });
    }

    fn hide_home(&self) {
        self.update_ui(|ui| ui.set_home_visible(false));
    }

    /// Mirror the recent projects list into the home screen.
    fn refresh_home_recents(&self) {
        let recents: Vec<RecentEntry> = self
            .recents
            .borrow()
            .entries()
            .iter()
            .map(|entry| RecentEntry {
                name: entry.name.clone().into(),
                path: entry.path.display().to_string().into(),
            })
            .collect();
        self.update_ui(move |ui| {
            ui.set_home_recents(ModelRc::new(VecModel::from(recents)));
        });
    }

    /// Remember whether the home screen is shown at startup.
    fn set_show_home(&self, enabled: bool) {
        {
            let mut config = self.config.borrow_mut();
            config.ui.show_home = enabled;
            if let Some(path) = &self.config_path {
                let _ = config.save(path);
            }
        }
        self.update_ui(move |ui| ui.set_home_show_on_startup(enabled));
    }

    /// Open one recent project from the home screen.
    fn open_recent_path(&self, path: &str) {
        let path = PathBuf::from(path);
        if path.is_dir() {
            self.open_project(&path);
            return;
        }
        self.recents.borrow_mut().remove(&path);
        if let Some(recents_path) = &self.recents_path {
            let _ = self.recents.borrow().save(recents_path);
        }
        self.refresh_home_recents();
        self.set_status(&format!("{} no longer exists", path.display()));
    }

    // ---- GitHub import --------------------------------------------------

    /// Show the import dialog.
    fn open_github_import(&self) {
        self.update_ui(|ui| {
            ui.set_github_url("".into());
            ui.set_github_error("".into());
            ui.set_github_busy(false);
            ui.set_github_visible(true);
        });
    }

    /// Clone `url` into a folder chosen by the user, then open it.
    fn import_github(&self, url: String) {
        let url = url.trim().to_string();
        if url.is_empty() {
            return;
        }
        let Some(name) = repo_name(&url) else {
            self.update_ui(|ui| {
                ui.set_github_error(
                    "Enter a repository URL like https://github.com/user/repo".into(),
                );
            });
            return;
        };
        let Some(parent) = rfd::FileDialog::new()
            .set_title("Clone the repository into…")
            .pick_folder()
        else {
            return;
        };
        self.update_ui(|ui| {
            ui.set_github_busy(true);
            ui.set_github_error("".into());
        });
        let ui_weak = self.ui.clone();
        self.runtime.spawn_blocking(move || {
            let destination = parent.join(&name);
            let result = if destination.exists() {
                Err(format!("{} already exists", destination.display()))
            } else {
                rustcraft_git::remote::run_git(&parent, &["clone", &url, &name])
                    .map(|_| destination)
                    .map_err(|err| err.to_string())
            };
            let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                ui.set_github_busy(false);
                match result {
                    Ok(destination) => {
                        ui.set_github_visible(false);
                        ui.invoke_github_cloned(destination.display().to_string().into());
                    }
                    Err(err) => ui.set_github_error(err.into()),
                }
            });
        });
    }

    // ---- Debugger -------------------------------------------------------

    /// Add or remove a breakpoint on the caret line of the active document.
    fn toggle_breakpoint(&self) {
        let Some((path, line)) = self.documents.borrow().active().map(|document| {
            let (line, _) = document.session.caret_line_col();
            (document.path.clone(), line as i32)
        }) else {
            return;
        };
        {
            let mut breakpoints = self.breakpoints.borrow_mut();
            if !breakpoints.remove(&(path.clone(), line)) {
                breakpoints.insert((path, line));
            }
        }
        self.refresh_code_view();
        self.sync_breakpoints();
    }

    /// Push the current breakpoints to a running adapter (one request per file).
    fn sync_breakpoints(&self) {
        let Some(client) = self.debug_client.borrow().clone() else {
            return;
        };
        let mut by_file: HashMap<PathBuf, Vec<i32>> = HashMap::new();
        for (path, line) in self.breakpoints.borrow().iter() {
            by_file.entry(path.clone()).or_default().push(line + 1);
        }
        self.runtime.spawn(async move {
            for (path, lines) in by_file {
                let arguments = serde_json::json!({
                    "source": { "path": path.to_string_lossy() },
                    "breakpoints": lines
                        .iter()
                        .map(|line| serde_json::json!({ "line": line }))
                        .collect::<Vec<_>>(),
                });
                let _ = client.request("setBreakpoints", arguments).await;
            }
        });
    }

    /// Start an LLDB session for the project's debug binary.
    fn start_debugging(&self) {
        if let Some(task) = self.debug_task.borrow().as_ref() {
            if !task.is_finished() {
                return;
            }
        }
        // A finished session leaves stale state behind.
        if let Some(client) = self.debug_client.borrow_mut().take() {
            client.shutdown();
        }
        self.debug_task.borrow_mut().take();

        let Some(root) = self.project_root() else {
            self.set_status("Open a project first");
            return;
        };
        // The selected run configuration decides what is launched; without
        // one the package binary is debugged.
        let launch =
            rustcraft_debug::LaunchFile::load(&launch_file_path(&root)).unwrap_or_default();
        let configuration = self
            .selected_launch
            .borrow()
            .as_ref()
            .and_then(|name| launch.get(name).cloned())
            .unwrap_or_default();

        let program = match &configuration.program {
            Some(program) => {
                let path = Path::new(program);
                if path.is_absolute() {
                    path.to_path_buf()
                } else {
                    root.join(path)
                }
            }
            None => {
                let package = self
                    .project
                    .borrow()
                    .as_ref()
                    .and_then(|project| project.manifest.package_name.clone());
                let Some(package) = package else {
                    self.set_status(
                        "Debugging needs a root package (workspace members aren't supported)",
                    );
                    return;
                };
                root.join("target")
                    .join("debug")
                    .join(format!("{package}{}", std::env::consts::EXE_SUFFIX))
            }
        };
        if !program.exists() {
            self.set_status(&format!(
                "Build the project first: {} is missing",
                program.display()
            ));
            return;
        }
        let cwd = match &configuration.cwd {
            Some(cwd) => root.join(cwd),
            None => root.clone(),
        };

        let client = match DebugClient::spawn(&self.runtime, "lldb-dap", &[]) {
            Ok(client) => Arc::new(client),
            Err(err) => {
                self.set_status(&format!("Cannot start lldb-dap: {err}"));
                return;
            }
        };
        let events = client.subscribe();
        let breakpoints: Vec<(PathBuf, i32)> = self.breakpoints.borrow().iter().cloned().collect();
        let task = self.runtime.spawn(run_debug_session(
            client.clone(),
            events,
            program,
            cwd,
            configuration.args,
            configuration.env,
            breakpoints,
            self.ui.clone(),
            self.debug_thread.clone(),
        ));
        *self.debug_client.borrow_mut() = Some(client);
        *self.debug_task.borrow_mut() = Some(task);
        self.update_ui(|ui| {
            ui.set_bottom_visible(true);
            ui.set_bottom_tab(5);
            ui.set_debug_running(true);
            ui.set_debug_status("Starting lldb-dap…".into());
            ui.set_debug_frames(ModelRc::new(VecModel::from(
                Vec::<slint::SharedString>::new(),
            )));
            ui.set_debug_variables(ModelRc::new(VecModel::from(
                Vec::<slint::SharedString>::new(),
            )));
        });
    }

    /// End the debug session and clear the Debug tab.
    fn stop_debugging(&self) {
        if let Some(client) = self.debug_client.borrow_mut().take() {
            client.shutdown();
        }
        if let Some(task) = self.debug_task.borrow_mut().take() {
            task.abort();
        }
        self.update_ui(|ui| {
            ui.set_debug_running(false);
            ui.set_debug_status("Stopped".into());
            ui.set_debug_frames(ModelRc::new(VecModel::from(
                Vec::<slint::SharedString>::new(),
            )));
            ui.set_debug_variables(ModelRc::new(VecModel::from(
                Vec::<slint::SharedString>::new(),
            )));
        });
    }

    /// Send an execution-control request (`continue`, `next`, `stepIn`, ...).
    fn debug_resume(&self, command: &str) {
        let Some(client) = self.debug_client.borrow().clone() else {
            return;
        };
        let thread_id = self.debug_thread.load(std::sync::atomic::Ordering::SeqCst);
        let command = command.to_string();
        self.runtime.spawn(async move {
            let _ = client
                .request(&command, serde_json::json!({ "threadId": thread_id }))
                .await;
        });
    }

    /// A compact description of the open project for the agent's system
    /// prompt: name, kind, root and workspace members.
    fn project_context(&self) -> String {
        let project = self.project.borrow();
        let Some(project) = project.as_ref() else {
            return String::new();
        };
        let manifest = &project.manifest;
        let mut context = format!(
            "Project: {} ({})\nRoot: {}",
            project.display_name(),
            project.kind.label().to_lowercase(),
            project.root().display()
        );
        if let Some(edition) = &manifest.edition {
            context.push_str(&format!("\nRust edition: {edition}"));
        }
        if !manifest.members.is_empty() {
            context.push_str(&format!(
                "\nWorkspace members: {}",
                manifest.members.join(", ")
            ));
        }
        context
    }

    /// Push the current chat state into the UI.
    fn refresh_chat_ui(&self) {
        self.sync_native_models();
        let state = self.chat.borrow();
        let entries: Vec<ChatMessage> = state
            .entries()
            .iter()
            .map(|entry| ChatMessage {
                role: entry.role,
                text: entry.text.clone().into(),
                detail: entry.detail.clone().into(),
            })
            .collect();
        let models: Vec<slint::SharedString> =
            state.model_labels().into_iter().map(Into::into).collect();
        let activity: Vec<slint::SharedString> = state
            .activity
            .iter()
            .map(|line| line.clone().into())
            .collect();
        let backends: Vec<slint::SharedString> = Backend::ALL
            .iter()
            .map(|backend| backend.label().into())
            .collect();
        let backend_index = state.backend.index();
        let model_index = state.model_index();
        let busy = match state.backend {
            Backend::OpenCode => state.opencode.busy,
            Backend::RustCraft => state.native.busy,
        };
        let connected = state.opencode.connected;
        let connection_status = state.opencode.status.clone();
        let server_url = state.opencode.server_url.clone();
        let permission = state.permission.as_ref().map(PendingPermission::card);
        let permission_diff: Vec<crate::chat::DiffLine> = match state.permission.as_ref() {
            Some(PendingPermission::Edit { diff, .. }) => crate::chat::diff_lines(diff),
            _ => Vec::new(),
        };
        let api_key_provider = state
            .native_model
            .as_ref()
            .and_then(|model| model.split_once('/'))
            .map(|(provider, _)| provider.to_string())
            .unwrap_or_default();
        let api_key_stored = if api_key_provider.is_empty() {
            false
        } else {
            let env = self
                .config
                .borrow()
                .agent
                .providers
                .iter()
                .find(|info| info.id == api_key_provider)
                .and_then(|info| info.api_key_env.clone());
            rustcraft_core::secrets::provider_key(&api_key_provider, env.as_deref()).is_some()
        };
        let native_ready = self.native_engine.borrow().is_some();
        let ready = state.ready(native_ready);
        let agent_status = match state.backend {
            Backend::OpenCode => state.opencode.status.clone(),
            Backend::RustCraft if native_ready => "RustCraft AI ready".to_string(),
            Backend::RustCraft => "No AI model provider configured".to_string(),
        };
        drop(state);
        let mcp_running = self.mcp_task.borrow().is_some();
        let mcp_endpoint = self.mcp_endpoint.borrow().clone().unwrap_or_default();
        let mcp_token = self.mcp_token.borrow().clone();
        let session_files: Vec<slint::SharedString> = self
            .agent_changes
            .borrow()
            .iter()
            .cloned()
            .map(Into::into)
            .collect();

        self.update_ui(move |ui| {
            ui.set_chat(ModelRc::new(VecModel::from(entries)));
            ui.set_chat_backends(ModelRc::new(VecModel::from(backends)));
            ui.set_chat_models(ModelRc::new(VecModel::from(models)));
            ui.set_chat_model(model_index);
            ui.set_chat_backend(backend_index);
            ui.set_chat_activity(ModelRc::new(VecModel::from(activity)));
            ui.set_chat_busy(busy);
            ui.set_agent_ready(ready);
            ui.set_agent_status(agent_status.into());
            ui.set_opencode_connected(connected);
            ui.set_opencode_status(connection_status.into());
            ui.set_opencode_url(server_url.into());
            ui.set_chat_api_key_provider(api_key_provider.into());
            ui.set_chat_api_key_stored(api_key_stored);
            ui.set_chat_mcp_running(mcp_running);
            ui.set_chat_mcp_endpoint(mcp_endpoint.into());
            ui.set_chat_mcp_token(mcp_token.into());
            ui.set_chat_session_files(ModelRc::new(VecModel::from(session_files)));
            let diff: Vec<UiDiffLine> = permission_diff
                .iter()
                .map(|line| UiDiffLine {
                    text: line.text.clone().into(),
                    kind: line.kind,
                })
                .collect();
            ui.set_chat_permission_diff(ModelRc::new(VecModel::from(diff)));
            match permission {
                Some((title, detail)) => {
                    ui.set_chat_permission_visible(true);
                    ui.set_chat_permission_title(title.into());
                    ui.set_chat_permission_detail(detail.into());
                }
                None => ui.set_chat_permission_visible(false),
            }
        });
    }

    /// Persist the selected backend and OpenCode URL.
    fn persist_chat_settings(&self) {
        let (backend, url) = {
            let state = self.chat.borrow();
            (state.backend, state.opencode.server_url.clone())
        };
        let mut config = self.config.borrow_mut();
        config.agent.preferred_backend = match backend {
            Backend::OpenCode => ConfigChatBackend::OpenCode,
            Backend::RustCraft => ConfigChatBackend::RustCraft,
        };
        config.agent.opencode_url = Some(url);
        if let Some(path) = &self.config_path {
            let _ = config.save(path);
        }
    }

    fn set_opencode_url(&self, url: String) {
        self.chat.borrow_mut().opencode.server_url = url.trim().to_string();
    }

    /// Provider id of the selected RustCraft AI model (`provider/model`).
    fn active_native_provider(&self) -> Option<String> {
        let state = self.chat.borrow();
        let model = state.native_model.as_ref()?;
        let (provider, _) = model.split_once('/')?;
        (!provider.is_empty()).then(|| provider.to_string())
    }

    /// Store an API key for the active native provider in the OS keychain.
    fn save_native_api_key(&self, key: String) {
        let key = key.trim().to_string();
        if key.is_empty() {
            return;
        }
        let Some(provider) = self.active_native_provider() else {
            self.set_status("Select a RustCraft AI model before saving an API key");
            return;
        };
        match rustcraft_core::secrets::set_provider_key(&provider, &key) {
            Ok(()) => {
                self.set_status(&format!("API key for {provider} saved in the OS keychain"));
                self.setup_native_agent();
            }
            Err(err) => self.set_status(&format!("Cannot save the API key: {err}")),
        }
    }

    fn select_backend(&self, index: i32) {
        self.chat.borrow_mut().backend = Backend::from_index(index);
        self.persist_chat_settings();
        self.refresh_chat_ui();
    }

    fn select_backend_by_name(&self, name: &str) {
        if let Some(index) = Backend::ALL
            .iter()
            .position(|backend| backend.label() == name)
        {
            self.select_backend(index as i32);
        }
    }

    fn select_chat_model_by_label(&self, label: &str) {
        let index = self
            .chat
            .borrow()
            .model_labels()
            .iter()
            .position(|candidate| candidate == label);
        if let Some(index) = index {
            self.select_chat_model(index as i32);
        }
    }

    /// Mirror the configured RustCraft providers into the chat model list.
    fn sync_native_models(&self) {
        let (models, selected) = {
            let config = self.config.borrow();
            let mut models = Vec::new();
            if let Some(default) = &config.agent.default_model {
                models.push(default.clone());
            }
            for provider in &config.agent.providers {
                for model in &provider.models {
                    let id = format!("{}/{}", provider.id, model);
                    if !models.contains(&id) {
                        models.push(id);
                    }
                }
            }
            (models, config.agent.default_model.clone())
        };
        let mut state = self.chat.borrow_mut();
        state.native_models = models;
        state.native_model = selected;
    }

    fn select_chat_model(&self, index: i32) {
        let backend = self.chat.borrow().backend;
        match backend {
            Backend::RustCraft => {
                let selected = {
                    let mut state = self.chat.borrow_mut();
                    let selected = state.native_models.get(index.max(0) as usize).cloned();
                    if selected.is_some() {
                        state.native_model = selected.clone();
                    }
                    selected
                };
                if let Some(selected) = selected {
                    {
                        let mut config = self.config.borrow_mut();
                        config.agent.default_model = Some(selected);
                        if let Some(path) = &self.config_path {
                            let _ = config.save(path);
                        }
                    }
                    self.setup_native_agent();
                }
                self.refresh_chat_ui();
            }
            Backend::OpenCode => {
                let (model, session, url) = {
                    let mut state = self.chat.borrow_mut();
                    let model = state.select_model(index);
                    (
                        model,
                        state.opencode.session.clone(),
                        state.opencode.server_url.clone(),
                    )
                };
                if let (Some(model), Some(session), Some(root)) =
                    (model, session, self.project_root())
                {
                    let client = OpenCodeClient::new(url).with_location(root);
                    let sender = self.chat_events.clone();
                    self.runtime.spawn(async move {
                        if let Err(err) = client.set_model(&session, &model).await {
                            let _ = sender.send(ChatEvent::Error(format!(
                                "Cannot select the OpenCode model: {err}"
                            )));
                        }
                    });
                }
                self.refresh_chat_ui();
            }
        }
    }

    /// Connect to the configured OpenCode server and keep the event stream
    /// open. Reconnecting aborts the previous stream.
    fn connect_opencode(&self) {
        let Some(root) = self.project_root() else {
            return;
        };
        self.persist_chat_settings();
        if let Some(task) = self.opencode_task.borrow_mut().take() {
            task.abort();
        }
        let (url, sender) = {
            let state = self.chat.borrow();
            (state.opencode.server_url.clone(), self.chat_events.clone())
        };
        let client = OpenCodeClient::new(url).with_location(root);
        let task = self.runtime.spawn(async move {
            let _ = sender.send(ChatEvent::Connection {
                connected: false,
                status: "Connecting to OpenCode…".into(),
            });
            match client.info().await {
                Ok(info) => {
                    let _ = sender.send(ChatEvent::Connection {
                        connected: true,
                        status: format!("OpenCode {} connected", info.version),
                    });
                    match client.models().await {
                        Ok(models) => {
                            let _ = sender.send(ChatEvent::Models(models));
                        }
                        Err(err) => {
                            let _ = sender.send(ChatEvent::Error(format!(
                                "Cannot load OpenCode models: {err}"
                            )));
                        }
                    }
                    // Surface a permission that was already pending when we connected.
                    if let Ok(pending) = client.pending_permissions().await {
                        if let Some(request) = pending.into_iter().next() {
                            let _ = sender.send(ChatEvent::Permission(Some(
                                PendingPermission::OpenCode(request),
                            )));
                        }
                    }
                    match client.subscribe_events().await {
                        Ok(mut events) => {
                            while let Some(event) = events.recv().await {
                                // Once a turn is idle, replace the streamed view
                                // with the canonical history (dedupes deltas and
                                // recovers chunks lost while disconnected).
                                if let OpenCodeEvent::Idle { session_id } = &event {
                                    if let Ok(messages) = client.messages(session_id).await {
                                        let entries = messages
                                            .iter()
                                            .flat_map(|message| message.chat_items())
                                            .map(ChatEntry::from_item)
                                            .collect();
                                        let _ = sender.send(ChatEvent::Replace {
                                            session_id: session_id.clone(),
                                            entries,
                                        });
                                    }
                                }
                                if let Some(chat) = opencode_event_to_chat(event) {
                                    let _ = sender.send(chat);
                                }
                            }
                            let _ = sender.send(ChatEvent::Connection {
                                connected: false,
                                status: "OpenCode disconnected".into(),
                            });
                        }
                        Err(err) => {
                            let _ = sender.send(ChatEvent::Connection {
                                connected: false,
                                status: format!("OpenCode events unavailable: {err}"),
                            });
                        }
                    }
                }
                Err(err) => {
                    let _ = sender.send(ChatEvent::Connection {
                        connected: false,
                        status: format!("OpenCode unavailable: {err}"),
                    });
                }
            }
        });
        *self.opencode_task.borrow_mut() = Some(task);
    }

    fn send_chat(&self, text: String) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        let backend = self.chat.borrow().backend;
        match backend {
            Backend::OpenCode => self.send_opencode(text),
            Backend::RustCraft => self.send_native(text),
        }
    }

    /// Send a message to OpenCode, creating the conversation on first use.
    fn send_opencode(&self, text: String) {
        let Some(root) = self.project_root() else {
            self.set_status("Open a project before using the AI assistant");
            return;
        };
        let (url, session, model) = {
            let state = self.chat.borrow();
            (
                state.opencode.server_url.clone(),
                state.opencode.session.clone(),
                state.opencode.model.clone(),
            )
        };
        {
            let mut state = self.chat.borrow_mut();
            state
                .opencode_entries
                .push(ChatEntry::new(ROLE_USER, text.clone()));
            state.opencode.busy = true;
        }
        self.refresh_chat_ui();

        let client = OpenCodeClient::new(url).with_location(root);
        let sender = self.chat_events.clone();
        let title: String = text.chars().take(60).collect();
        self.runtime.spawn(async move {
            let (session, created) = match session {
                Some(id) => (id, false),
                None => match client.create_session(Some(&title), model.as_ref()).await {
                    Ok(info) => {
                        let _ = sender.send(ChatEvent::Session {
                            id: info.id.clone(),
                        });
                        (info.id, true)
                    }
                    Err(err) => {
                        let _ = sender.send(ChatEvent::Error(format!(
                            "Cannot create an OpenCode conversation: {err}"
                        )));
                        return;
                    }
                },
            };
            if !created {
                if let Some(model) = &model {
                    if let Err(err) = client.set_model(&session, model).await {
                        let _ = sender.send(ChatEvent::Error(format!(
                            "Cannot select the OpenCode model: {err}"
                        )));
                    }
                }
            }
            match client.prompt(&session, &text).await {
                Ok(()) => {
                    let _ = sender.send(ChatEvent::Busy {
                        session_id: session,
                        busy: true,
                    });
                }
                Err(err) => {
                    let _ = sender.send(ChatEvent::Error(format!(
                        "OpenCode did not accept the message: {err}"
                    )));
                }
            }
        });
    }

    /// Send a message through the built-in RustCraft agent.
    fn send_native(&self, text: String) {
        let Some(engine) = self.native_engine.borrow().clone() else {
            self.set_status("Configure a model provider to use RustCraft AI");
            return;
        };
        let history = self.chat.borrow_mut().take_native_history();
        {
            let mut state = self.chat.borrow_mut();
            state
                .rustcraft_entries
                .push(ChatEntry::new(ROLE_USER, text.clone()));
            state.native.busy = true;
        }
        self.refresh_chat_ui();

        let sender = self.chat_events.clone();
        self.runtime.spawn(async move {
            let mut history = history;
            let result = engine.run(AgentMode::Code, &mut history, &text).await;
            let _ = sender.send(ChatEvent::NativeHistory(history));
            match result {
                Ok(reply) => {
                    let _ = sender.send(ChatEvent::NativeReply(reply.content));
                }
                Err(err) => {
                    let _ = sender.send(ChatEvent::Error(format!("RustCraft AI: {err}")));
                }
            }
            let _ = sender.send(ChatEvent::NativeDone);
        });
    }

    fn stop_chat(&self) {
        let (backend, session, url) = {
            let state = self.chat.borrow();
            (
                state.backend,
                state.opencode.session.clone(),
                state.opencode.server_url.clone(),
            )
        };
        match backend {
            Backend::OpenCode => {
                if let (Some(session), Some(root)) = (session, self.project_root()) {
                    let client = OpenCodeClient::new(url).with_location(root);
                    let sender = self.chat_events.clone();
                    self.runtime.spawn(async move {
                        match client.interrupt(&session).await {
                            Ok(()) => {
                                let _ = sender.send(ChatEvent::Busy {
                                    session_id: session,
                                    busy: false,
                                });
                            }
                            Err(err) => {
                                let _ = sender
                                    .send(ChatEvent::Error(format!("Cannot stop OpenCode: {err}")));
                            }
                        }
                    });
                }
            }
            Backend::RustCraft => {
                self.set_status("The RustCraft agent stops after its current step")
            }
        }
    }

    /// Answer the pending permission card (0 = reject, 1 = allow once,
    /// 2 = always allow).
    fn resolve_chat_permission(&self, choice: i32) {
        let Some(pending) = self.chat.borrow_mut().permission.take() else {
            return;
        };
        // Files the agent touched, marked in the Git panel for review.
        let touched: Vec<PathBuf> = if choice != 0 {
            match &pending {
                PendingPermission::Edit { paths, .. } => paths.clone(),
                PendingPermission::OpenCode(request)
                    if ["edit", "write", "patch"]
                        .iter()
                        .any(|action| request.action.contains(action)) =>
                {
                    request.resources.iter().map(PathBuf::from).collect()
                }
                _ => Vec::new(),
            }
        } else {
            Vec::new()
        };
        match pending {
            PendingPermission::OpenCode(request) => {
                let decision = match choice {
                    0 => PermissionDecision::Reject,
                    2 => PermissionDecision::Always,
                    _ => PermissionDecision::Once,
                };
                if let Some(root) = self.project_root() {
                    let url = self.chat.borrow().opencode.server_url.clone();
                    let client = OpenCodeClient::new(url).with_location(root);
                    let sender = self.chat_events.clone();
                    self.runtime.spawn(async move {
                        if let Err(err) = client
                            .reply_permission(&request.session_id, &request.id, decision)
                            .await
                        {
                            let _ = sender.send(ChatEvent::Error(format!(
                                "Cannot answer the OpenCode permission request: {err}"
                            )));
                        }
                    });
                }
            }
            PendingPermission::Native { request_id, .. } => {
                if let Some(broker) = self.permission_broker.borrow().as_ref() {
                    broker.resolve(request_id, choice != 0);
                }
            }
            PendingPermission::Edit { proposal_id, .. } => {
                if let Some(broker) = self.proposal_broker.borrow().as_ref() {
                    broker.resolve(proposal_id, choice != 0);
                }
            }
        }
        self.chat.borrow_mut().advance_permission();
        if !touched.is_empty() {
            if let Some(root) = self.project_root() {
                {
                    let mut changes = self.agent_changes.borrow_mut();
                    for path in &touched {
                        changes.insert(project_relative(&root, path));
                    }
                }
                self.refresh_git();
            }
        }
        self.refresh_chat_ui();
    }

    /// Start a fresh conversation for the active backend.
    fn new_chat(&self) {
        let backend = self.chat.borrow().backend;
        {
            let mut state = self.chat.borrow_mut();
            state.permission = None;
            state.pending_permissions.clear();
            match backend {
                Backend::OpenCode => {
                    state.opencode_entries.clear();
                    state.opencode.session = None;
                    state.opencode.busy = false;
                }
                Backend::RustCraft => {
                    state.rustcraft_entries.clear();
                    state.native.history.clear();
                    state.native.busy = false;
                }
            }
        }
        self.refresh_chat_ui();
    }

    /// Build the built-in agent for the current project and forward its IDE
    /// events to the chat panel.
    ///
    /// The permission/proposal brokers and the event channel are created even
    /// without a model provider: the MCP endpoint served by the IDE shares
    /// them, so external agents' edits are approved through the same card.
    fn setup_native_agent(&self) {
        let Some(root) = self.project_root() else {
            return;
        };
        let permissions = self
            .permissions
            .borrow()
            .clone()
            .unwrap_or_else(|| Arc::new(PermissionManager::new(&root)));
        let (events, mut receiver) = broadcast::channel(64);
        let broker = Arc::new(PermissionBroker::default());
        let proposals = Arc::new(ProposalBroker::default());
        *self.permission_broker.borrow_mut() = Some(broker.clone());
        *self.proposal_broker.borrow_mut() = Some(proposals.clone());
        *self.agent_events.borrow_mut() = Some(events.clone());

        let sender = self.chat_events.clone();
        self.runtime.spawn(async move {
            while let Ok(event) = receiver.recv().await {
                match event {
                    IdeEvent::AgentActivity(activity) => {
                        let _ = sender.send(ChatEvent::Activity {
                            session_id: String::new(),
                            line: format!("{} {}", activity.kind.label(), activity.summary),
                        });
                    }
                    IdeEvent::PermissionRequested {
                        request_id,
                        capability,
                        summary,
                        ..
                    } => {
                        let _ =
                            sender.send(ChatEvent::Permission(Some(PendingPermission::Native {
                                request_id,
                                title: format!("Allow {}?", capability.label()),
                                detail: summary,
                            })));
                    }
                    IdeEvent::FileEditProposed {
                        proposal_id, files, ..
                    } => {
                        let diff = files
                            .iter()
                            .map(|file| file.diff())
                            .collect::<Vec<_>>()
                            .join("\n");
                        let title = match files.as_slice() {
                            [file] => format!("Apply changes to {}?", file.path.display()),
                            files => format!("Apply changes to {} files?", files.len()),
                        };
                        let paths = files.iter().map(|file| file.path.clone()).collect();
                        let _ = sender.send(ChatEvent::Permission(Some(PendingPermission::Edit {
                            proposal_id,
                            title,
                            diff,
                            paths,
                        })));
                    }
                    _ => {}
                }
            }
        });

        // The engine itself needs a configured model provider.
        let provider = {
            let config = self.config.borrow();
            native_provider(&config)
        };
        let Some(provider) = provider else {
            *self.native_engine.borrow_mut() = None;
            self.refresh_chat_ui();
            return;
        };
        let registry = self.tool_registry();
        let engine = AgentEngine::new(
            Arc::new(provider),
            Arc::new(registry),
            permissions,
            broker,
            events,
            root,
        )
        .with_proposals(proposals)
        .with_project_context(self.project_context());
        *self.native_engine.borrow_mut() = Some(Arc::new(engine));
        self.refresh_chat_ui();
    }

    fn bottom_tab_selected(&self, index: i32) {
        self.update_ui(|ui| ui.set_bottom_tab(index));
        if index == 4 {
            self.ensure_terminal();
        }
        if index == 5 {
            self.refresh_launch_configurations();
        }
    }

    /// Reload `.rustcraft/launch.toml` and show the run configurations.
    fn refresh_launch_configurations(&self) {
        let Some(root) = self.project_root() else {
            return;
        };
        let file = rustcraft_debug::LaunchFile::load(&launch_file_path(&root)).unwrap_or_default();
        let names: Vec<slint::SharedString> = file
            .configurations
            .iter()
            .map(|configuration| configuration.name.clone().into())
            .collect();
        let selected = self.selected_launch.borrow().clone();
        let index = selected
            .and_then(|name| {
                file.configurations
                    .iter()
                    .position(|configuration| configuration.name == name)
            })
            .map(|index| index as i32)
            .unwrap_or(if names.is_empty() { -1 } else { 0 });
        *self.selected_launch.borrow_mut() = file
            .configurations
            .get(index.max(0) as usize)
            .map(|configuration| configuration.name.clone());
        self.update_ui(move |ui| {
            ui.set_debug_configurations(ModelRc::new(VecModel::from(names)));
            ui.set_debug_configuration(index);
        });
    }

    /// Start the shell on first use (or after a project switch).
    fn ensure_terminal(&self) {
        if self.terminal.borrow().is_some() {
            return;
        }
        self.terminal_exited.set(false);
        let cwd = self
            .project
            .borrow()
            .as_ref()
            .map(|project| project.root().to_path_buf())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
        let (cols, rows) = *self.terminal_size.borrow();
        match TerminalSession::spawn(&cwd, cols, rows) {
            Ok(session) => {
                *self.terminal.borrow_mut() = Some(session);
                self.set_status("Terminal started");
            }
            Err(err) => self.set_status(&format!("Terminal unavailable: {err}")),
        }
    }

    /// Throw the terminal away and start a fresh shell.
    fn restart_terminal(&self) {
        *self.terminal.borrow_mut() = None;
        *self.terminal_generation.borrow_mut() = 0;
        self.ensure_terminal();
    }

    /// Copy new terminal output to the UI when the screen changed.
    fn poll_terminal(&self) {
        let mut terminal = self.terminal.borrow_mut();
        let Some(session) = terminal.as_mut() else {
            return;
        };
        if !session.is_running() {
            if !self.terminal_exited.get() {
                self.terminal_exited.set(true);
                drop(terminal);
                self.set_status("Terminal shell exited - use Tools > Restart Terminal");
            }
            return;
        }
        let generation = session.generation();
        if generation == *self.terminal_generation.borrow() {
            return;
        }
        *self.terminal_generation.borrow_mut() = generation;
        let snapshot = session.snapshot();
        drop(terminal);
        if let Some(ui) = self.ui.upgrade() {
            apply_terminal_snapshot(&ui, &snapshot);
        }
    }

    fn terminal_input(&self, key: TerminalKey, text: &str, control: bool) {
        let Some(data) = terminal_key_bytes(key, text, control) else {
            return;
        };
        self.ensure_terminal();
        if let Some(session) = self.terminal.borrow().as_ref() {
            let _ = session.write(data.as_bytes());
        }
    }

    fn terminal_resized(&self, columns: f32, rows: f32) {
        if columns < 1.0 || rows < 1.0 {
            return;
        }
        let cols = (columns as u16).clamp(20, 500);
        let rows = (rows as u16).clamp(5, 200);
        if *self.terminal_size.borrow() == (cols, rows) {
            return;
        }
        *self.terminal_size.borrow_mut() = (cols, rows);
        if let Some(session) = self.terminal.borrow().as_ref() {
            let _ = session.resize(cols, rows);
        }
    }
}

/// Return a compact, type-aware glyph for an explorer entry.
fn explorer_icon(name: &str, is_dir: bool) -> &'static str {
    if is_dir {
        return "📁";
    }

    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "cargo.toml" => "T",
        "cargo.lock" => "🔒",
        ".gitignore" | ".gitattributes" | ".gitmodules" => "◆",
        _ if lower.ends_with(".rs") => "🦀",
        _ if lower.ends_with(".md") || lower.ends_with(".txt") => "M",
        _ if lower.ends_with(".json") => "{}",
        _ if lower.ends_with(".toml") => "T",
        _ if lower.ends_with(".yaml") || lower.ends_with(".yml") => "≋",
        _ if lower.ends_with(".html") || lower.ends_with(".htm") => "◇",
        _ if lower.ends_with(".css") || lower.ends_with(".scss") => "#",
        _ if lower.ends_with(".js")
            || lower.ends_with(".jsx")
            || lower.ends_with(".ts")
            || lower.ends_with(".tsx") =>
        {
            "JS"
        }
        _ if lower.ends_with(".png")
            || lower.ends_with(".jpg")
            || lower.ends_with(".jpeg")
            || lower.ends_with(".gif")
            || lower.ends_with(".svg")
            || lower.ends_with(".webp") =>
        {
            "▧"
        }
        _ if lower.ends_with(".sh") || lower.ends_with(".bash") || lower.ends_with(".ps1") => "⌘",
        _ if lower.ends_with(".dll")
            || lower.ends_with(".so")
            || lower.ends_with(".dylib")
            || lower.ends_with(".exe") =>
        {
            "⚙"
        }
        _ => "•",
    }
}

/// Whether a diagnostic file path refers to the active document.
fn problem_matches_path(
    problem_file: &str,
    active_path: &Path,
    project_root: Option<&Path>,
) -> bool {
    if problem_file.is_empty() {
        return false;
    }
    let candidate = Path::new(problem_file);
    let resolved = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else if let Some(root) = project_root {
        root.join(candidate)
    } else {
        candidate.to_path_buf()
    };
    if resolved == active_path {
        return true;
    }
    match (
        std::fs::canonicalize(&resolved),
        std::fs::canonicalize(active_path),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => {
            let normalize = |path: &Path| path.to_string_lossy().replace('\\', "/").to_lowercase();
            let a = normalize(&resolved);
            let b = normalize(active_path);
            a == b || b.ends_with(&a) || a.ends_with(&b)
        }
    }
}

fn diagnostic_to_ui(diagnostic: &CargoDiagnostic) -> DiagnosticItem {
    DiagnosticItem {
        file: diagnostic
            .file
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default()
            .into(),
        line: diagnostic.line.unwrap_or(0) as i32,
        column: diagnostic.column.unwrap_or(0) as i32,
        severity: match diagnostic.severity {
            DiagnosticSeverity::Error => 0,
            DiagnosticSeverity::Warning => 1,
            DiagnosticSeverity::Note | DiagnosticSeverity::Help => 2,
        },
        message: diagnostic
            .message
            .lines()
            .next()
            .unwrap_or_default()
            .to_string()
            .into(),
    }
}

/// Plain snapshot of editor state, safe to move into a UI-thread closure.
struct DocumentSnapshot {
    /// (title, absolute path, modified)
    tabs: Vec<(String, String, bool)>,
    active_tab: i32,
    active_file: String,
    has_document: bool,
    modified: bool,
}

fn apply_document_snapshot(ui: &App, snapshot: DocumentSnapshot) {
    let tabs: Vec<EditorTab> = snapshot
        .tabs
        .into_iter()
        .map(|(title, path, modified)| EditorTab {
            title: title.into(),
            path: path.into(),
            modified,
        })
        .collect();
    ui.set_tabs(ModelRc::new(VecModel::from(tabs)));
    ui.set_active_tab(snapshot.active_tab);
    ui.set_active_file(snapshot.active_file.into());
    ui.set_has_document(snapshot.has_document);
    ui.set_document_modified(snapshot.modified);
}

/// Local port the in-IDE MCP endpoint listens on.
const MCP_PORT: u16 = 8765;

/// Per-project debugger run configurations.
fn launch_file_path(root: &Path) -> PathBuf {
    root.join(".rustcraft").join("launch.toml")
}

/// Repository name from a Git URL (`https://…/repo.git`, `git@host:user/repo`).
fn repo_name(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches('/');
    let last = url.rsplit(|c| c == '/' || c == ':').next()?;
    let name = last.trim_end_matches(".git");
    (!name.is_empty()).then(|| name.to_string())
}

/// Drive one lldb-dap session: handshake, breakpoints and event handling.
///
/// Runs on the Tokio runtime and only touches Slint through
/// `upgrade_in_event_loop`.
async fn run_debug_session(
    client: Arc<DebugClient>,
    mut events: broadcast::Receiver<rustcraft_debug::Event>,
    program: PathBuf,
    cwd: PathBuf,
    args: Vec<String>,
    env: std::collections::BTreeMap<String, String>,
    breakpoints: Vec<(PathBuf, i32)>,
    ui: slint::Weak<App>,
    thread: Arc<std::sync::atomic::AtomicI64>,
) {
    if let Err(err) = client
        .request(
            "initialize",
            serde_json::json!({
                "clientID": "rustcraft",
                "adapterID": "lldb-dap",
                "linesStartAt1": true,
                "columnsStartAt1": true,
                "pathFormat": "path",
                "supportsVariableType": true,
            }),
        )
        .await
    {
        set_debug_status(&ui, format!("Initialize failed: {err}"));
        return;
    }

    // `launch` may only answer after configurationDone, so don't await it.
    let launch_client = client.clone();
    tokio::spawn(async move {
        let _ = launch_client
            .request(
                "launch",
                serde_json::json!({
                    "program": program.to_string_lossy(),
                    "cwd": cwd.to_string_lossy(),
                    "args": args,
                    "env": env,
                    "stopOnEntry": false,
                    "console": "internalConsole",
                }),
            )
            .await;
    });

    loop {
        let event = match events.recv().await {
            Ok(event) => event,
            Err(_) => break,
        };
        match event.event.as_str() {
            "initialized" => {
                let mut by_file: HashMap<PathBuf, Vec<i32>> = HashMap::new();
                for (path, line) in &breakpoints {
                    by_file.entry(path.clone()).or_default().push(line + 1);
                }
                for (path, lines) in by_file {
                    let _ = client
                        .request(
                            "setBreakpoints",
                            serde_json::json!({
                                "source": { "path": path.to_string_lossy() },
                                "breakpoints": lines
                                    .iter()
                                    .map(|line| serde_json::json!({ "line": line }))
                                    .collect::<Vec<_>>(),
                            }),
                        )
                        .await;
                }
                let _ = client
                    .request("configurationDone", serde_json::json!({}))
                    .await;
                set_debug_status(&ui, "Running");
            }
            "stopped" => {
                let thread_id = event.body["threadId"].as_i64().unwrap_or(1);
                thread.store(thread_id, std::sync::atomic::Ordering::SeqCst);
                let reason = event.body["reason"]
                    .as_str()
                    .unwrap_or("paused")
                    .to_string();
                load_stopped_state(&client, &ui, thread_id, &reason).await;
            }
            "continued" => set_debug_status(&ui, "Running"),
            "terminated" | "exited" => {
                set_debug_status(&ui, "Terminated");
                let _ = ui.upgrade_in_event_loop(|ui| ui.set_debug_running(false));
                break;
            }
            _ => {}
        }
    }
}

/// Fetch the stack and the top frame's variables after a stop.
async fn load_stopped_state(
    client: &DebugClient,
    ui: &slint::Weak<App>,
    thread_id: i64,
    reason: &str,
) {
    set_debug_status(ui, format!("Paused ({reason})"));
    let Ok(stack) = client
        .request("stackTrace", serde_json::json!({ "threadId": thread_id }))
        .await
    else {
        return;
    };
    let frames_json = stack.body["stackFrames"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let frames: Vec<slint::SharedString> = frames_json
        .iter()
        .map(|frame| {
            let id = frame["id"].as_i64().unwrap_or(0);
            let name = frame["name"].as_str().unwrap_or("?");
            let path = frame["source"]["path"].as_str().unwrap_or("");
            let line = frame["line"].as_i64().unwrap_or(0);
            if path.is_empty() {
                format!("#{id} {name}").into()
            } else {
                format!("#{id} {name} - {}:{line}", short_path(path)).into()
            }
        })
        .collect();
    set_debug_frames(ui, frames);

    let Some(frame_id) = frames_json.first().and_then(|frame| frame["id"].as_i64()) else {
        return;
    };
    let Ok(scopes) = client
        .request("scopes", serde_json::json!({ "frameId": frame_id }))
        .await
    else {
        return;
    };
    let mut variables = Vec::new();
    for scope in scopes.body["scopes"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        let reference = scope["variablesReference"].as_i64().unwrap_or(0);
        if reference == 0 {
            continue;
        }
        let Ok(list) = client
            .request(
                "variables",
                serde_json::json!({ "variablesReference": reference }),
            )
            .await
        else {
            continue;
        };
        for variable in list.body["variables"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            let name = variable["name"].as_str().unwrap_or("?");
            let value = variable["value"].as_str().unwrap_or("");
            variables.push(format!("{name} = {value}").into());
        }
    }
    set_debug_variables(ui, variables);
}

fn short_path(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

fn set_debug_status(ui: &slint::Weak<App>, text: impl Into<slint::SharedString>) {
    let text = text.into();
    let _ = ui.upgrade_in_event_loop(move |ui| ui.set_debug_status(text));
}

fn set_debug_frames(ui: &slint::Weak<App>, frames: Vec<slint::SharedString>) {
    let _ = ui.upgrade_in_event_loop(move |ui| {
        ui.set_debug_frames(ModelRc::new(VecModel::from(frames)));
    });
}

fn set_debug_variables(ui: &slint::Weak<App>, variables: Vec<slint::SharedString>) {
    let _ = ui.upgrade_in_event_loop(move |ui| {
        ui.set_debug_variables(ModelRc::new(VecModel::from(variables)));
    });
}

/// A random bearer token for the MCP endpoint.///
/// Seeded from the clock and the process id (no extra dependencies): good
/// enough for a token that only guards a loopback listener for one session.
fn generate_token() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    let mut state = nanos ^ ((std::process::id() as u64) << 32) ^ 0x9E37_79B9_7F4A_7C15;
    let mut token = String::with_capacity(32);
    for _ in 0..4 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        token.push_str(&format!("{:08x}", state as u32));
    }
    token
}

/// Normalize a path for comparison with Git's repo-relative paths: strip the
/// project root when present and use forward slashes.
fn project_relative(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    relative
        .to_string_lossy()
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_string()
}

/// Plain snapshot of Git state, safe to move into a UI-thread closure.
struct GitSnapshot {
    branch: String,
    upstream: String,
    ahead: i32,
    behind: i32,
    files: Vec<GitFileItem>,
    history: Vec<GitCommitItem>,
    branches: Vec<GitBranchItem>,
}

fn collect_git_snapshot(git: &GitRepo, agent_changes: &BTreeSet<String>) -> GitSnapshot {
    let status = git.status().unwrap_or_default();
    GitSnapshot {
        branch: status.branch.unwrap_or_default(),
        upstream: status.upstream.unwrap_or_default(),
        ahead: status.ahead as i32,
        behind: status.behind as i32,
        files: status
            .files
            .iter()
            .map(|file| GitFileItem {
                path: file.path.as_str().into(),
                state: file.state.short().into(),
                staged: file.staged,
                agent: agent_changes.contains(&file.path.replace('\\', "/")),
            })
            .collect(),
        history: git
            .history(40)
            .unwrap_or_default()
            .into_iter()
            .map(|commit| GitCommitItem {
                id: commit.id.chars().take(8).collect::<String>().into(),
                summary: commit.summary.into(),
                author: commit.author.into(),
            })
            .collect(),
        branches: git
            .branches()
            .unwrap_or_default()
            .into_iter()
            .map(|branch| GitBranchItem {
                name: branch.name.into(),
                is_head: branch.is_head,
                is_remote: branch.is_remote,
            })
            .collect(),
    }
}

fn apply_git_snapshot(ui: &App, snapshot: GitSnapshot) {
    ui.set_git_available(true);
    ui.set_git_branch(snapshot.branch.into());
    ui.set_git_upstream(snapshot.upstream.into());
    ui.set_git_ahead(snapshot.ahead);
    ui.set_git_behind(snapshot.behind);
    ui.set_git_files(ModelRc::new(VecModel::from(snapshot.files)));
    ui.set_git_history(ModelRc::new(VecModel::from(snapshot.history)));
    ui.set_git_branches(ModelRc::new(VecModel::from(snapshot.branches)));
}

fn apply_git_unavailable(ui: &App) {
    ui.set_git_available(false);
    ui.set_git_branch("".into());
    ui.set_git_upstream("".into());
    ui.set_git_ahead(0);
    ui.set_git_behind(0);
    ui.set_git_files(ModelRc::new(VecModel::from(Vec::<GitFileItem>::new())));
    ui.set_git_history(ModelRc::new(VecModel::from(Vec::<GitCommitItem>::new())));
    ui.set_git_branches(ModelRc::new(VecModel::from(Vec::<GitBranchItem>::new())));
    ui.set_git_diff("".into());
}

/// Push a snapshot of streaming Cargo results to the UI thread.
fn push_snapshot(ui: &Weak<App>, output: &str, problems: &[DiagnosticItem], tests: &str) {
    let output = output.to_string();
    let problems = problems.to_vec();
    let tests = tests.to_string();
    let ui = ui.clone();
    let _ = ui.upgrade_in_event_loop(move |ui| {
        ui.set_output_text(output.into());
        ui.set_problems(ModelRc::new(VecModel::from(problems)));
        ui.set_test_output(tests.into());
    });
}

/// Resolve `value` as a color, falling back to `fallback` when invalid.
fn color_of(value: &str, fallback: &str) -> slint::Color {
    let (r, g, b) = parse_hex_color(value)
        .or_else(|| parse_hex_color(fallback))
        .unwrap_or((0xd7, 0xda, 0xe0));
    slint::Color::from_rgb_u8(r, g, b)
}

/// Syntax colors resolved from the editable theme.
#[derive(Clone)]
struct SyntaxPalette {
    comment: slint::Color,
    keyword: slint::Color,
    type_name: slint::Color,
    function: slint::Color,
    macro_name: slint::Color,
    string: slint::Color,
    number: slint::Color,
    lifetime: slint::Color,
    attribute: slint::Color,
    operator: slint::Color,
    punctuation: slint::Color,
    identifier: slint::Color,
}

impl SyntaxPalette {
    fn from_config(config: &ThemeConfig) -> Self {
        let defaults = ThemeConfig::default();
        let syntax = &config.syntax;
        let default = &defaults.syntax;
        Self {
            comment: color_of(&syntax.comment, &default.comment),
            keyword: color_of(&syntax.keyword, &default.keyword),
            type_name: color_of(&syntax.type_name, &default.type_name),
            function: color_of(&syntax.function, &default.function),
            macro_name: color_of(&syntax.macro_name, &default.macro_name),
            string: color_of(&syntax.string, &default.string),
            number: color_of(&syntax.number, &default.number),
            lifetime: color_of(&syntax.lifetime, &default.lifetime),
            attribute: color_of(&syntax.attribute, &default.attribute),
            operator: color_of(&syntax.operator, &default.operator),
            punctuation: color_of(&syntax.punctuation, &default.punctuation),
            identifier: color_of(&syntax.identifier, &default.identifier),
        }
    }

    fn color(&self, kind: TokenKind) -> slint::Color {
        match kind {
            TokenKind::Comment => self.comment,
            TokenKind::Keyword => self.keyword,
            TokenKind::Type => self.type_name,
            TokenKind::Function => self.function,
            TokenKind::Macro => self.macro_name,
            TokenKind::String | TokenKind::Char => self.string,
            TokenKind::Number => self.number,
            TokenKind::Lifetime => self.lifetime,
            TokenKind::Attribute => self.attribute,
            TokenKind::Operator => self.operator,
            TokenKind::Punctuation => self.punctuation,
            TokenKind::Identifier => self.identifier,
        }
    }
}

/// Copy a [`ThemeConfig`] into the Slint `Theme` global.
fn apply_theme_colors(ui: &App, theme: &ThemeConfig) {
    let defaults = ThemeConfig::default();
    let colors = &theme.ui;
    let default = &defaults.ui;
    let global = ui.global::<Theme>();
    global.set_bg(color_of(&colors.background, &default.background));
    global.set_panel(color_of(&colors.panel, &default.panel));
    global.set_panel_alt(color_of(&colors.panel_alt, &default.panel_alt));
    global.set_border(color_of(&colors.border, &default.border));
    global.set_hover(color_of(&colors.hover, &default.hover));
    global.set_selection(color_of(&colors.selection, &default.selection));
    global.set_text(color_of(&colors.text, &default.text));
    global.set_text_muted(color_of(&colors.text_muted, &default.text_muted));
    global.set_text_faint(color_of(&colors.text_faint, &default.text_faint));
    global.set_accent(color_of(&colors.accent, &default.accent));
    global.set_accent_soft(color_of(&colors.accent_soft, &default.accent_soft));
    global.set_success(color_of(&colors.success, &default.success));
    global.set_warning(color_of(&colors.warning, &default.warning));
    global.set_error(color_of(&colors.error, &default.error));
    global.set_info(color_of(&colors.info, &default.info));
    global.set_overlay(color_of(&colors.overlay, &default.overlay));
}

fn set_clipboard(text: &str) {
    if let Ok(mut clipboard) = arboard::Clipboard::new() {
        let _ = clipboard.set_text(text.to_string());
    }
}

fn get_clipboard() -> Option<String> {
    let mut clipboard = arboard::Clipboard::new().ok()?;
    clipboard.get_text().ok()
}

/// Relative, display-friendly key for a diagnostic file.
fn file_key(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .map(|relative| relative.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| path.to_string_lossy().into_owned())
}

fn diagnostics_to_items(
    diagnostics: &[rustcraft_lsp::Diagnostic],
    file: &str,
) -> Vec<DiagnosticItem> {
    diagnostics
        .iter()
        .map(|diagnostic| DiagnosticItem {
            file: file.into(),
            line: diagnostic.range.start.line as i32 + 1,
            column: diagnostic.range.start.character as i32 + 1,
            severity: match diagnostic.severity {
                Some(1) => 0,
                Some(2) => 1,
                _ => 2,
            },
            message: diagnostic.message.lines().next().unwrap_or_default().into(),
        })
        .collect()
}

/// Collect diagnostics from both LSP styles (pull on request, push when the
/// server sends them), aggregated per file, and feed the Problems panel.
fn spawn_diagnostics_worker(
    client: LspClient,
    ui_weak: Weak<App>,
    root: PathBuf,
) -> mpsc::UnboundedSender<PathBuf> {
    let (sender, mut requests) = mpsc::unbounded_channel::<PathBuf>();
    let mut pushed = client.diagnostics_receiver();

    tokio::spawn(async move {
        let mut by_file: HashMap<String, Vec<DiagnosticItem>> = HashMap::new();

        loop {
            let update: Option<(String, Vec<DiagnosticItem>)> = tokio::select! {
                path = requests.recv() => {
                    let Some(path) = path else { break };
                    match client.pull_diagnostics(&path).await {
                        Ok(diagnostics) => {
                            let key = file_key(&path, &root);
                            Some((key, diagnostics_to_items(&diagnostics, &file_key(&path, &root))))
                        }
                        Err(_) => None,
                    }
                }
                published = pushed.recv() => {
                    let Ok(published) = published else { continue };
                    let Some(path) = rustcraft_lsp::uri_to_path(&published.uri) else { continue };
                    let key = file_key(&path, &root);
                    Some((key, diagnostics_to_items(&published.diagnostics, &file_key(&path, &root))))
                }
            };

            let Some((key, items)) = update else { continue };
            if items.is_empty() {
                by_file.remove(&key);
            } else {
                by_file.insert(key, items);
            }
            let all: Vec<DiagnosticItem> = by_file.values().flatten().cloned().collect();
            let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                ui.set_problems(ModelRc::new(VecModel::from(all)));
            });
        }
    });

    sender
}

/// Push a rustup detection result into the toolchain dialog.
fn apply_toolchain_report(
    ui: &App,
    report: &rustcraft_project::toolchain::ToolchainReport,
    project_target: &str,
) {
    let items: Vec<ToolchainItem> = report
        .installed
        .iter()
        .map(|installed| ToolchainItem {
            name: installed.name.as_str().into(),
            channel: installed.channel.label().into(),
            is_default: installed.is_default,
            is_active: report.active.as_deref() == Some(installed.name.as_str()),
        })
        .collect();
    ui.set_toolchain_items(ModelRc::new(VecModel::from(items)));
    ui.set_toolchain_active(report.active.clone().unwrap_or_default().into());
    let targets: Vec<slint::SharedString> = report
        .targets
        .iter()
        .map(|target| target.as_str().into())
        .collect();
    ui.set_toolchain_targets(ModelRc::new(VecModel::from(targets)));
    ui.set_toolchain_build_target_input(project_target.into());
}

/// Push a terminal screen snapshot into the UI.
fn apply_terminal_snapshot(ui: &App, snapshot: &TerminalSnapshot) {
    let mut runs: Vec<TerminalRunData> = Vec::new();
    for (line_index, line) in snapshot.lines.iter().enumerate() {
        for run in &line.runs {
            runs.push(TerminalRunData {
                line: line_index as i32,
                column: run.column as i32,
                columns: run.columns as i32,
                text: run.text.as_str().into(),
                foreground: terminal_color(run.foreground, false),
                background: terminal_color(run.background, true),
                bold: run.bold,
            });
        }
    }
    ui.set_terminal_runs(ModelRc::new(VecModel::from(runs)));
    ui.set_terminal_cursor_line(snapshot.cursor_row as i32);
    ui.set_terminal_cursor_column(snapshot.cursor_col as i32);
    ui.set_terminal_cursor_visible(snapshot.cursor_visible);
}

/// Map a terminal color to a Slint color using the xterm 256 palette.
fn terminal_color(color: TerminalColor, background: bool) -> slint::Color {
    let (r, g, b) = match color {
        TerminalColor::Default => {
            if background {
                (0x1b, 0x1c, 0x20)
            } else {
                (0xd7, 0xda, 0xe0)
            }
        }
        TerminalColor::Rgb(r, g, b) => (r, g, b),
        TerminalColor::Indexed(index) => indexed_color(index),
    };
    slint::Color::from_rgb_u8(r, g, b)
}

fn indexed_color(index: u8) -> (u8, u8, u8) {
    const BASE: [(u8, u8, u8); 16] = [
        (12, 12, 12),
        (197, 15, 31),
        (19, 161, 14),
        (193, 156, 0),
        (0, 55, 218),
        (136, 23, 152),
        (58, 150, 221),
        (204, 204, 204),
        (118, 118, 118),
        (231, 72, 86),
        (22, 198, 12),
        (249, 241, 165),
        (59, 120, 255),
        (180, 0, 158),
        (97, 214, 214),
        (242, 242, 242),
    ];
    match index {
        0..=15 => BASE[index as usize],
        16..=231 => {
            let value = index - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            (level(value / 36), level((value % 36) / 6), level(value % 6))
        }
        _ => {
            let grey = 8 + (index - 232) * 10;
            (grey, grey, grey)
        }
    }
}

/// Translate a semantic key into the byte sequence a pty expects.
fn terminal_key_bytes(key: TerminalKey, text: &str, control: bool) -> Option<String> {
    if key == TerminalKey::Char {
        if control && text.chars().count() == 1 {
            let ch = text.chars().next()?;
            if ch.is_ascii_alphabetic() {
                let byte = (ch.to_ascii_uppercase() as u8) - b'@';
                return Some(char::from(byte).to_string());
            }
        }
        return Some(text.to_string());
    }
    let sequence = match key {
        TerminalKey::Enter => "\r",
        TerminalKey::Backspace => "\u{7f}",
        TerminalKey::Tab => "\t",
        TerminalKey::Escape => "\u{1b}",
        TerminalKey::Up => "\u{1b}[A",
        TerminalKey::Down => "\u{1b}[B",
        TerminalKey::Right => "\u{1b}[C",
        TerminalKey::Left => "\u{1b}[D",
        TerminalKey::Home => "\u{1b}[H",
        TerminalKey::End => "\u{1b}[F",
        TerminalKey::Delete => "\u{1b}[3~",
        TerminalKey::PageUp => "\u{1b}[5~",
        TerminalKey::PageDown => "\u{1b}[6~",
        TerminalKey::Char => unreachable!(),
    };
    Some(sequence.to_string())
}

/// Build the native model provider from the RustCraft configuration.
///
/// `default_model` is `provider_id/model_id`; the provider entry supplies the
/// OpenAI-compatible endpoint and the environment variable holding its key.
fn native_provider(config: &RustCraftConfig) -> Option<OpenAiCompatibleProvider> {
    let default_model = config.agent.default_model.as_deref()?;
    let (provider_id, model) = default_model.split_once('/')?;
    let provider = config
        .agent
        .providers
        .iter()
        .find(|provider| provider.id == provider_id)?;
    Some(OpenAiCompatibleProvider::from_config(provider, model))
}

/// Map an OpenCode server event onto a chat event.
fn opencode_event_to_chat(event: OpenCodeEvent) -> Option<ChatEvent> {
    fn activity(icon: &str, tool: &str, detail: &str) -> String {
        let detail = detail.trim();
        if detail.is_empty() {
            format!("{icon} {tool}")
        } else {
            format!("{icon} {tool} - {detail}")
        }
    }
    match event {
        OpenCodeEvent::TextDelta { session_id, delta } => {
            Some(ChatEvent::Delta { session_id, delta })
        }
        OpenCodeEvent::ToolCalled {
            session_id,
            tool,
            detail,
        } => Some(ChatEvent::Activity {
            session_id,
            line: activity("?", &tool, &detail),
        }),
        OpenCodeEvent::ToolSucceeded {
            session_id,
            tool,
            detail,
        } => Some(ChatEvent::Activity {
            session_id,
            line: activity("?", &tool, &detail),
        }),
        OpenCodeEvent::ToolFailed {
            session_id,
            tool,
            detail,
        } => Some(ChatEvent::Activity {
            session_id,
            line: activity("?", &tool, &detail),
        }),
        OpenCodeEvent::PermissionAsked(request) => Some(ChatEvent::Permission(Some(
            PendingPermission::OpenCode(request),
        ))),
        OpenCodeEvent::PermissionReplied {
            session_id,
            request_id,
        } => Some(ChatEvent::PermissionReplied {
            session_id,
            request_id,
        }),
        OpenCodeEvent::ExecutionStarted { session_id } => Some(ChatEvent::Busy {
            session_id,
            busy: true,
        }),
        OpenCodeEvent::ExecutionSucceeded { session_id } | OpenCodeEvent::Idle { session_id } => {
            Some(ChatEvent::Busy {
                session_id,
                busy: false,
            })
        }
        OpenCodeEvent::ExecutionFailed { error, .. } => Some(ChatEvent::Error(error)),
        OpenCodeEvent::Connected | OpenCodeEvent::Unknown => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_names_are_parsed_from_common_urls() {
        assert_eq!(
            repo_name("https://github.com/user/demo"),
            Some("demo".into())
        );
        assert_eq!(
            repo_name("https://github.com/user/demo.git"),
            Some("demo".into())
        );
        assert_eq!(
            repo_name("https://github.com/user/demo/"),
            Some("demo".into())
        );
        assert_eq!(
            repo_name("git@github.com:user/demo.git"),
            Some("demo".into())
        );
        assert_eq!(repo_name(""), None);
        assert_eq!(repo_name(".git"), None);
    }

    #[test]
    fn project_relative_normalizes_for_git_comparison() {
        let root = Path::new(r"C:\work\demo");
        // Absolute paths inside the project are stripped to repo-relative form.
        assert_eq!(
            project_relative(root, Path::new(r"C:\work\demo\src\main.rs")),
            "src/main.rs"
        );
        // Already-relative paths just get normalized separators.
        assert_eq!(
            project_relative(root, Path::new("src\\lib.rs")),
            "src/lib.rs"
        );
        assert_eq!(project_relative(root, Path::new("./a.rs")), "a.rs");
        // Paths outside the root keep their full (normalized) form.
        assert_eq!(
            project_relative(root, Path::new(r"C:\other\b.rs")),
            "C:/other/b.rs"
        );
    }
}
