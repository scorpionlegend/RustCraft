//! Wires Slint callbacks to IDE services.
//!
//! All mutable state lives in [`Inner`] on the UI thread. Background work
//! (Cargo, toolchain detection) sends snapshots back through
//! `slint::invoke_from_event_loop` / `upgrade_in_event_loop`.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use slint::{ModelRc, VecModel, Weak};
use tokio::{runtime::Handle, task::JoinHandle};

use rustcraft_cargo::{
    CargoDiagnostic, CargoEvent, CargoRequest, CargoRunner, CargoSubcommand, DiagnosticSeverity,
};
use rustcraft_core::{permissions::PermissionManager, recents::RecentProjects};
use rustcraft_git::GitRepo;
use rustcraft_project::{
    ARCHIVE_EXTENSION, CreateProjectRequest, EngineArch, ProjectCategory, RustProject,
    create_project, export_project, import_project, scan_file_tree, template_preview, toolchain,
};

use crate::{
    App, CategoryInfo, ChatMessage, DiagnosticItem, EditorTab, ExplorerEntry, GitBranchItem,
    GitCommitItem, GitFileItem, MenuItemData,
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
        let inner = Rc::new(Inner {
            ui,
            runtime,
            project: RefCell::new(None),
            #[allow(dead_code)] // consumed by the agent permission phases
            permissions: RefCell::new(None),
            entries: RefCell::new(Vec::new()),
            tree: RefCell::new(TreeViewState::default()),
            documents: RefCell::new(DocumentSet::default()),
            cargo_task: RefCell::new(None),
            recents: RefCell::new(recents),
            recents_path,
            git: RefCell::new(None),
            watcher_timer: RefCell::new(None),
        });
        inner.initialize();
        wire(&inner);
    }
}

struct Inner {
    ui: Weak<App>,
    runtime: Handle,
    project: RefCell<Option<RustProject>>,
    #[allow(dead_code)] // consumed by the agent permission phases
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
}

fn wire(inner: &Rc<Inner>) {
    let Some(ui) = inner.ui.upgrade() else {
        return;
    };

    let this = inner.clone();
    ui.on_menu_toggled(move |index| this.toggle_menu(index));

    let this = inner.clone();
    ui.on_menu_action(move |action| this.dispatch_menu_action(action.as_str()));

    let this = inner.clone();
    ui.on_entry_activated(move |path, is_dir| this.activate_entry(path.as_str(), is_dir));

    let this = inner.clone();
    ui.on_tab_selected(move |index| this.select_tab(index));

    let this = inner.clone();
    ui.on_tab_closed(move |index| this.close_tab(index));

    let this = inner.clone();
    ui.on_text_edited(move |index, text| this.on_text_edited(index, text.as_str()));

    let this = inner.clone();
    ui.on_save_requested(move || this.save_active());

    let this = inner.clone();
    ui.on_build_requested(move || this.start_cargo(CargoSubcommand::Build));

    let this = inner.clone();
    ui.on_check_requested(move || this.start_cargo(CargoSubcommand::Check));

    let this = inner.clone();
    ui.on_test_requested(move || this.start_cargo(CargoSubcommand::Test));

    let this = inner.clone();
    ui.on_run_requested(move || this.start_cargo(CargoSubcommand::Run));

    let this = inner.clone();
    ui.on_stop_requested(move || this.stop_cargo());

    let this = inner.clone();
    ui.on_format_requested(move || this.start_cargo(CargoSubcommand::Fmt));

    let this = inner.clone();
    ui.on_problem_activated(move |file, line| this.open_problem(file.as_str(), line));

    let this = inner.clone();
    ui.on_open_project_requested(move || this.open_project_dialog());

    let this = inner.clone();
    ui.on_refresh_requested(move || this.rescan_tree());

    let this = inner.clone();
    ui.on_bottom_tab_selected(move |index| {
        this.update_ui(|ui| ui.set_bottom_tab(index));
    });

    let this = inner.clone();
    ui.on_bottom_close_requested(move || {
        this.update_ui(|ui| ui.set_bottom_visible(false));
    });

    let this = inner.clone();
    ui.on_chat_send(move |_text| {
        this.set_status("Configure a model provider to use the AI assistant")
    });

    let this = inner.clone();
    ui.on_wizard_create_requested(move |name, parent, category, engine_arch| {
        this.create_project_from_wizard(
            name.as_str(),
            parent.as_str(),
            category,
            engine_arch,
        )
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
}

impl Inner {
    fn initialize(&self) {
        self.update_ui(|ui| {
            ui.set_entries(ModelRc::new(VecModel::from(Vec::<ExplorerEntry>::new())));
            ui.set_tabs(ModelRc::new(VecModel::from(Vec::<EditorTab>::new())));
            ui.set_problems(ModelRc::new(VecModel::from(Vec::<DiagnosticItem>::new())));
            ui.set_chat(ModelRc::new(VecModel::from(Vec::<ChatMessage>::new())));
            ui.set_menu_items(ModelRc::new(VecModel::from(Vec::<MenuItemData>::new())));
        });
        self.initialize_wizard();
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
        let archs: Vec<slint::SharedString> =
            EngineArch::ALL.iter().map(|arch| arch.label().into()).collect();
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

    fn create_project_from_wizard(&self, name: &str, parent: &str, category: i32, engine_arch: i32) {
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
        if let Some(root) = self.project.borrow().as_ref().map(|p| p.root().to_path_buf()) {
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
        if let Some(root) = self.project.borrow().as_ref().map(|p| p.root().to_path_buf()) {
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

        self.remember_project(&root, &name);
        *self.project.borrow_mut() = Some(project);
        *self.permissions.borrow_mut() = Some(Arc::new(PermissionManager::new(&root)));
        *self.git.borrow_mut() = GitRepo::open(&root).ok();
        *self.entries.borrow_mut() = entries;
        self.tree.borrow_mut().clear();
        self.documents.borrow_mut().clear();

        self.refresh_tree();
        self.refresh_documents();
        self.refresh_git();

        self.update_ui(|ui| {
            ui.set_project_name(name.into());
            ui.set_project_path(root.to_string_lossy().into_owned().into());
        });
        self.set_status("Project opened");
        self.detect_toolchain(root);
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
        let mut recents = self.recents.borrow_mut();
        recents.record(root.to_path_buf(), name.to_string());
        if let Some(path) = &self.recents_path {
            if let Err(err) = recents.save(path) {
                eprintln!("cannot save recent projects: {err}");
            }
        }
    }

    fn open_recent(&self, action: &str) {
        let index: usize = action
            .trim_start_matches("recent:")
            .parse()
            .unwrap_or(usize::MAX);
        let entry = self.recents.borrow().entries().get(index).cloned();
        match entry {
            Some(recent) => {
                if recent.path.is_dir() {
                    self.open_project(&recent.path);
                } else {
                    self.recents.borrow_mut().remove(&recent.path);
                    if let Some(path) = &self.recents_path {
                        let _ = self.recents.borrow().save(path);
                    }
                    self.set_status(&format!(
                        "Project no longer exists: {}",
                        recent.path.display()
                    ));
                }
            }
            None => self.set_status("Unknown recent project"),
        }
    }

    fn refresh_git(&self) {
        let snapshot = self.git.borrow().as_ref().map(collect_git_snapshot);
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
                .map(|repo| collect_git_snapshot(&repo));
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
        let Some(root) = self.project.borrow().as_ref().map(|p| p.root().to_path_buf()) else {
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
            let root = self.project.borrow().as_ref().map(|p| p.root().to_path_buf());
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
            }
            Err(err) => self.set_status(&format!("Cannot open {}: {err}", resolved.display())),
        }
    }

    fn document_snapshot(&self) -> DocumentSnapshot {
        let root = self.project.borrow().as_ref().map(|p| p.root().to_path_buf());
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
        let texts = documents
            .documents()
            .iter()
            .map(|document| document.text())
            .collect();
        let active = documents.active();
        let active_file = active
            .map(|document| display_path(root.as_deref(), &document.path))
            .unwrap_or_default();
        let active_path = active
            .map(|document| document.path.to_string_lossy().into_owned())
            .unwrap_or_default();

        DocumentSnapshot {
            tabs,
            texts,
            active_tab: documents.active_index() as i32,
            active_file,
            active_path,
            has_document: active.is_some(),
            modified: active.map(|document| document.modified).unwrap_or(false),
        }
    }

    fn refresh_documents(&self) {
        let snapshot = self.document_snapshot();
        self.update_ui(move |ui| apply_document_snapshot(ui, snapshot));
    }

    /// Recreate the editor surface: clearing the active path now and restoring
    /// the snapshot on the next event-loop iteration guarantees the text widget
    /// is rebuilt with the new buffer (after undo, reload, replace-all, ...).
    fn refresh_documents_forced(&self) {
        self.update_ui(|ui| ui.set_active_document_path("".into()));
        let snapshot = self.document_snapshot();
        let ui_weak = self.ui.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = ui_weak.upgrade() {
                apply_document_snapshot(&ui, snapshot);
            }
        });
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
        self.documents.borrow_mut().close(index as usize);
        self.refresh_documents();
    }

    fn on_text_edited(&self, index: i32, text: &str) {
        if index >= 0 {
            self.documents
                .borrow_mut()
                .update_text_at(index as usize, text);
        }
        self.refresh_tab_strip();
    }

    fn save_active(&self) {
        let result = self.documents.borrow_mut().save_active();
        match result {
            Ok(Some(path)) => {
                self.refresh_tab_strip();
                self.refresh_git();
                self.set_status(&format!("Saved {}", path.display()));
            }
            Ok(None) => self.set_status("No file open"),
            Err(err) => self.set_status(&format!("Save failed: {err}")),
        }
    }

    fn undo_document(&self) {
        if self.documents.borrow_mut().undo_active() {
            self.refresh_tab_strip();
            self.refresh_documents_forced();
        }
    }

    fn redo_document(&self) {
        if self.documents.borrow_mut().redo_active() {
            self.refresh_tab_strip();
            self.refresh_documents_forced();
        }
    }

    fn reload_document(&self) {
        match self.documents.borrow_mut().reload_active() {
            Ok(Some(path)) => {
                self.refresh_documents_forced();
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
            self.refresh_documents_forced();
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

    fn open_problem(&self, file: &str, line: i32) {
        if file.is_empty() {
            self.set_status("This problem has no source location");
            return;
        }
        self.open_file(Path::new(file));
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
        let Some(root) = self.project.borrow().as_ref().map(|p| p.root().to_path_buf()) else {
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
        });

        let ui_weak = self.ui.clone();
        let handle = self.runtime.spawn(async move {
            let runner = CargoRunner::new(&root);
            let request = CargoRequest::new(subcommand);

            let mut output = String::new();
            let mut test_output = String::new();
            let mut problems: Vec<DiagnosticItem> = Vec::new();
            let mut pending = 0usize;

            let result = runner
                .run(&request, |event| {
                    match event {
                        CargoEvent::Output { line, .. } => {
                            output.push_str(&line);
                            output.push('\n');
                            if subcommand == CargoSubcommand::Test {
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
                Err(err) => (format!("{} could not run: {err}", subcommand.as_str()), false),
            };

            let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                ui.set_cargo_running(false);
                ui.set_status_message(message.into());
                if subcommand == CargoSubcommand::Test {
                    ui.set_bottom_tab(2);
                } else if has_problems {
                    ui.set_bottom_tab(1);
                }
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
                    item("Open Project…", "", "open-project", true),
                    item("Open Project Archive…", "", "open-bundle", true),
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
                item("Cut", "Ctrl+X", "cut", false),
                item("Copy", "Ctrl+C", "copy", false),
                item("Paste", "Ctrl+V", "paste", false),
                separator(),
                item("Find…", "Ctrl+F", "find", false),
                item("Replace…", "Ctrl+H", "replace", false),
            ],
            2 => vec![
                item("Toggle Explorer", "", "toggle-explorer", true),
                item("Toggle Bottom Panel", "", "toggle-bottom", true),
                item("Toggle AI Panel", "", "toggle-ai", true),
            ],
            3 => vec![
                item("Build", "Ctrl+B", "build", has_project && !running),
                item("Check", "", "check", has_project && !running),
                item("Test", "", "test", has_project && !running),
                item("Run", "F5", "run", has_project && !running),
                separator(),
                item("Clippy", "", "clippy", has_project && !running),
                item("Format", "", "format", has_project && !running),
                separator(),
                item("Stop", "", "stop", running),
            ],
            4 => vec![
                item("Terminal", "", "terminal", false),
                item("Git", "", "git", has_project),
                item("Toolchains…", "", "toolchains", false),
                item("Settings…", "", "settings", false),
            ],
            5 => vec![
                item("New Chat", "", "new-chat", false),
                item("Manage Providers…", "", "manage-providers", false),
            ],
            _ => vec![
                item("About RustCraft", "", "about", true),
                item("Documentation", "", "documentation", false),
            ],
        }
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
            "toggle-bottom" => {
                self.update_ui(|ui| ui.set_bottom_visible(!ui.get_bottom_visible()))
            }
            "toggle-ai" => self.update_ui(|ui| ui.set_ai_visible(!ui.get_ai_visible())),
            "build" => self.start_cargo(CargoSubcommand::Build),
            "check" => self.start_cargo(CargoSubcommand::Check),
            "test" => self.start_cargo(CargoSubcommand::Test),
            "run" => self.start_cargo(CargoSubcommand::Run),
            "clippy" => self.start_cargo(CargoSubcommand::Clippy),
            "format" => self.start_cargo(CargoSubcommand::Fmt),
            "stop" => self.stop_cargo(),
            "new-project" => self.open_wizard(),
            "git" => {
                self.update_ui(|ui| {
                    ui.set_bottom_visible(true);
                    ui.set_bottom_tab(3);
                });
                self.refresh_git();
            }
            "about" => self.set_status(
                "RustCraft 0.1.0 - Rust IDE with first-class AI agent integration",
            ),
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
    texts: Vec<String>,
    active_tab: i32,
    active_file: String,
    active_path: String,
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
    let texts: Vec<slint::SharedString> = snapshot.texts.into_iter().map(Into::into).collect();
    ui.set_tabs(ModelRc::new(VecModel::from(tabs)));
    ui.set_document_texts(ModelRc::new(VecModel::from(texts)));
    ui.set_active_tab(snapshot.active_tab);
    ui.set_active_file(snapshot.active_file.into());
    ui.set_active_document_path(snapshot.active_path.into());
    ui.set_has_document(snapshot.has_document);
    ui.set_document_modified(snapshot.modified);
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

fn collect_git_snapshot(git: &GitRepo) -> GitSnapshot {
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
fn push_snapshot(
    ui: &Weak<App>,
    output: &str,
    problems: &[DiagnosticItem],
    tests: &str,
) {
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
