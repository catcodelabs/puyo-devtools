mod api;
mod dialogs;

use api::{
    clear_removed, fetch_batch_items, fetch_batches, fetch_merge_log, fetch_oyup_manifest,
    fetch_pkg_index, fetch_removed_index, fetch_slots, promote_batch, push_manifest, ClientConfig,
};
use eframe::egui;
use pdt_core::{
    auth_config_path, lint_oyup_content, load_auth_config, save_auth_config, AuthConfig,
    BatchItemInfo, MergeEntry,
};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Packages,
    Promote,
    Auth,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum IndexSource {
    Installed, // pkgindex.txt
    Removed,   // rmpkgindex.toml
}

enum TaskResult {
    InstalledIndex(Result<Vec<String>, String>),
    RemovedIndex(Result<(Vec<String>, String), String>),
    Slots(Result<Vec<String>, String>),
    Batches {
        slot: String,
        res: Result<Vec<String>, String>,
    },
    BatchItems {
        batch_id: String,
        res: Result<Vec<BatchItemInfo>, String>,
    },
    MergeLog {
        slot: String,
        res: Result<HashMap<String, MergeEntry>, String>,
    },
    Manifest {
        pkg: String,
        res: Result<String, String>,
    },
    Action {
        label: String,
        res: Result<String, String>,
    },
}

struct PdtUiApp {
    tab: Tab,
    remote: String,
    pushed_repo: String,
    user: String,
    token: String,

    index_source: IndexSource,
    packages: Vec<String>,
    removed_packages: Vec<String>,
    removed_raw_toml: String,
    filter: String,
    selected_pkg: Option<String>,
    manifest_preview: String,

    available_slots: Vec<String>,
    selected_slot: String,
    available_batches: Vec<String>,
    selected_batch: String,
    batch_items: Vec<BatchItemInfo>,
    merge_entries: HashMap<String, MergeEntry>,

    busy: bool,
    log: String,
    tx: Sender<TaskResult>,
    rx: Receiver<TaskResult>,
}

impl Default for PdtUiApp {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        let saved = load_auth_config().unwrap_or_default();
        let initial_log = match auth_config_path() {
            Some(path) if path.exists() => {
                format!("Loaded auth config from {}.", path.display())
            }
            _ => "Ready. Refresh pkgindex.txt / rmpkgindex.toml or configure Auth.".to_string(),
        };

        Self {
            tab: Tab::Packages,
            remote: saved
                .remote
                .unwrap_or_else(|| "https://voxy.lancat.de/puyo-repo".to_string()),
            pushed_repo: saved.pushed_repo.unwrap_or_else(|| "puyo-repo".to_string()),
            user: saved.user.unwrap_or_default(),
            token: saved.token.unwrap_or_default(),
            index_source: IndexSource::Installed,
            packages: Vec::new(),
            removed_packages: Vec::new(),
            removed_raw_toml: String::new(),
            filter: String::new(),
            selected_pkg: None,
            manifest_preview: String::new(),
            available_slots: Vec::new(),
            selected_slot: String::new(),
            available_batches: Vec::new(),
            selected_batch: String::new(),
            batch_items: Vec::new(),
            merge_entries: HashMap::new(),
            busy: false,
            log: initial_log,
            tx,
            rx,
        }
    }
}

impl PdtUiApp {
    fn config(&self) -> ClientConfig {
        ClientConfig {
            remote: self.remote.clone(),
            user: self.user.clone(),
            token: self.token.clone(),
            pushed_repo: self.pushed_repo.clone(),
        }
    }

    fn save_auth(&mut self) {
        let cfg = AuthConfig {
            remote: Some(self.remote.clone()),
            user: Some(self.user.clone()),
            token: Some(self.token.clone()),
            pushed_repo: Some(self.pushed_repo.clone()),
        };
        match save_auth_config(&cfg) {
            Ok(()) => {
                let path_str = auth_config_path()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "auth.toml".to_string());
                self.log = format!("Saved auth config to {path_str}.");
            }
            Err(e) => {
                self.log = format!("Failed saving auth config: {e}");
                dialogs::error("Save Auth Error", &e.to_string());
            }
        }
    }

    fn is_batch_merged(&self, batch_id: &str) -> bool {
        self.merge_entries.contains_key(batch_id)
    }

    fn batch_label(&self, batch_id: &str) -> String {
        if self.is_batch_merged(batch_id) {
            format!("{batch_id} (merged)")
        } else {
            batch_id.to_string()
        }
    }

    fn poll_tasks(&mut self) {
        let mut auto_fetch_slot: Option<String> = None;
        let mut auto_fetch_batch: Option<(String, String)> = None;

        while let Ok(msg) = self.rx.try_recv() {
            self.busy = false;
            match msg {
                TaskResult::InstalledIndex(Ok(list)) => {
                    self.log = format!("Loaded {} packages from pkgindex.txt.", list.len());
                    self.packages = list;
                }
                TaskResult::InstalledIndex(Err(e)) => {
                    self.log = format!("Index error: {e}");
                    dialogs::error("Index Error", &e);
                }
                TaskResult::RemovedIndex(Ok((list, raw))) => {
                    self.log = format!(
                        "Loaded {} removed entries from rmpkgindex.toml.",
                        list.len()
                    );
                    self.removed_packages = list;
                    self.removed_raw_toml = raw;
                    if self.selected_pkg.is_none() && !self.removed_raw_toml.is_empty() {
                        self.manifest_preview = self.removed_raw_toml.clone();
                    }
                }
                TaskResult::RemovedIndex(Err(e)) => {
                    self.log = format!("Removed index error: {e}");
                    dialogs::error("Removed Index Error", &e);
                }
                TaskResult::Slots(Ok(slots)) => {
                    self.log = format!("Loaded {} available slots.", slots.len());
                    self.available_slots = slots;
                    if !self.available_slots.contains(&self.selected_slot) {
                        self.selected_slot =
                            self.available_slots.first().cloned().unwrap_or_default();
                    }
                    self.available_batches.clear();
                    self.selected_batch.clear();
                    self.batch_items.clear();
                    self.merge_entries.clear();
                    if !self.selected_slot.is_empty() {
                        auto_fetch_slot = Some(self.selected_slot.clone());
                    }
                }
                TaskResult::Slots(Err(e)) => {
                    self.log = format!("Slots fetch failed: {e}");
                    dialogs::error("Slots Error", &e);
                }
                TaskResult::Batches { slot, res: Ok(batches) } => {
                    self.log = format!("Loaded {} batches for slot '{slot}'.", batches.len());
                    self.available_batches = batches;
                    if !self.available_batches.contains(&self.selected_batch) {
                        self.selected_batch =
                            self.available_batches.first().cloned().unwrap_or_default();
                    }
                    self.batch_items.clear();
                    if !self.selected_slot.is_empty() && !self.selected_batch.is_empty() {
                        auto_fetch_batch =
                            Some((self.selected_slot.clone(), self.selected_batch.clone()));
                    }
                }
                TaskResult::Batches { slot, res: Err(e) } => {
                    self.available_batches.clear();
                    self.selected_batch.clear();
                    self.batch_items.clear();
                    self.log = format!("Batches fetch failed for '{slot}': {e}");
                    dialogs::error("Batches Error", &e);
                }
                TaskResult::BatchItems { batch_id, res: Ok(items) } => {
                    self.batch_items = items;
                    self.log = format!(
                        "Loaded {} staged items for batch '{batch_id}'.",
                        self.batch_items.len()
                    );
                }
                TaskResult::BatchItems { batch_id, res: Err(e) } => {
                    self.batch_items.clear();
                    self.log = format!("Batch items fetch failed for '{batch_id}': {e}");
                }
                TaskResult::MergeLog { slot, res: Ok(entries) } => {
                    self.merge_entries = entries;
                    self.log = format!(
                        "Loaded {} merge log entries for slot '{slot}'.",
                        self.merge_entries.len()
                    );
                }
                TaskResult::MergeLog { slot, res: Err(e) } => {
                    self.merge_entries.clear();
                    self.log = format!("Merge log fetch failed for '{slot}': {e}");
                }
                TaskResult::Manifest { pkg, res: Ok(txt) } => {
                    self.selected_pkg = Some(pkg.clone());
                    self.manifest_preview = txt;
                    self.log = format!("Loaded {pkg}.oyup");
                }
                TaskResult::Manifest { pkg, res: Err(e) } => {
                    self.selected_pkg = Some(pkg);
                    self.manifest_preview = if self.index_source == IndexSource::Removed
                        && !self.removed_raw_toml.is_empty()
                    {
                        format!(
                            "No separate .oyup found ({e}).\n\n--- rmpkgindex.toml ---\n{}",
                            self.removed_raw_toml
                        )
                    } else {
                        format!("Error: {e}")
                    };
                    self.log = format!("Manifest error: {e}");
                }
                TaskResult::Action { label, res: Ok(out) } => {
                    self.log = format!("{label} OK:\n{out}");
                    if label == "Promote" && !self.selected_slot.is_empty() {
                        auto_fetch_slot = Some(self.selected_slot.clone());
                    }
                }
                TaskResult::Action { label, res: Err(e) } => {
                    self.log = format!("{label} failed: {e}");
                    dialogs::error(&format!("{label} Failed"), &e);
                }
            }
        }

        if let Some(slot) = auto_fetch_slot {
            self.spawn_fetch_batches_and_merge_log(slot);
        } else if let Some((slot, batch_id)) = auto_fetch_batch {
            self.spawn_fetch_batch_items(slot, batch_id);
        }
    }

    fn spawn_refresh_active_index(&mut self) {
        self.busy = true;
        let remote = self.remote.clone();
        let tx = self.tx.clone();
        match self.index_source {
            IndexSource::Installed => {
                self.log = "Fetching pkgindex.txt...".to_string();
                thread::spawn(move || {
                    let res = fetch_pkg_index(&remote).map_err(|e| e.to_string());
                    let _ = tx.send(TaskResult::InstalledIndex(res));
                });
            }
            IndexSource::Removed => {
                self.log = "Fetching rmpkgindex.toml...".to_string();
                thread::spawn(move || {
                    let res = fetch_removed_index(&remote).map_err(|e| e.to_string());
                    let _ = tx.send(TaskResult::RemovedIndex(res));
                });
            }
        }
    }

    fn spawn_fetch_slots(&mut self) {
        self.busy = true;
        self.log = "Fetching available slots...".to_string();
        let cfg = self.config();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = fetch_slots(&cfg).map_err(|e| e.to_string());
            let _ = tx.send(TaskResult::Slots(res));
        });
    }

    fn spawn_fetch_batches_and_merge_log(&mut self, slot: String) {
        self.busy = true;
        self.log = format!("Fetching batches and merge.txt for slot '{slot}'...");
        let cfg = self.config();
        let slot_batches = slot.clone();
        let slot_merge = slot.clone();
        let cfg_merge = cfg.clone();
        let tx_batches = self.tx.clone();
        let tx_merge = self.tx.clone();

        thread::spawn(move || {
            let res = fetch_batches(&cfg, &slot_batches).map_err(|e| e.to_string());
            let _ = tx_batches.send(TaskResult::Batches {
                slot: slot_batches,
                res,
            });
        });

        thread::spawn(move || {
            let res = fetch_merge_log(&cfg_merge, &slot_merge).map_err(|e| e.to_string());
            let _ = tx_merge.send(TaskResult::MergeLog {
                slot: slot_merge,
                res,
            });
        });
    }

    fn spawn_fetch_batch_items(&mut self, slot: String, batch_id: String) {
        self.busy = true;
        self.log = format!("Fetching staged items for batch '{batch_id}'...");
        let cfg = self.config();
        let batch_for_req = batch_id.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = fetch_batch_items(&cfg, &slot, &batch_for_req).map_err(|e| e.to_string());
            let _ = tx.send(TaskResult::BatchItems { batch_id, res });
        });
    }

    fn spawn_fetch_manifest(&mut self, pkg: String) {
        self.busy = true;
        self.log = format!("Fetching {pkg}.oyup...");
        let remote = self.remote.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = fetch_oyup_manifest(&remote, &pkg).map_err(|e| e.to_string());
            let _ = tx.send(TaskResult::Manifest { pkg, res });
        });
    }

    fn spawn_action<F>(&mut self, label: &str, f: F)
    where
        F: FnOnce() -> anyhow::Result<String> + Send + 'static,
    {
        self.busy = true;
        self.log = format!("Running {label}...");
        let label = label.to_string();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = f().map_err(|e| e.to_string());
            let _ = tx.send(TaskResult::Action { label, res });
        });
    }

    fn trigger_push_oyup(&mut self) {
        let Some(path) = dialogs::pick_oyup_file() else {
            return;
        };
        let pkg = Path::new(&path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown")
            .to_string();
        match fs::read_to_string(&path) {
            Ok(content) => {
                let issues = lint_oyup_content(&content);
                let msg = if issues.is_empty() {
                    format!(
                        "Push '{pkg}.oyup' to '{}' as '{}'?",
                        self.pushed_repo, self.user
                    )
                } else {
                    format!(
                        "Lint warnings for '{pkg}.oyup':\n- {}\n\nPush anyway to '{}' as '{}'?",
                        issues.join("\n- "),
                        self.pushed_repo,
                        self.user
                    )
                };
                if dialogs::confirm("Confirm Push", &msg) {
                    let cfg = self.config();
                    self.spawn_action("Push", move || push_manifest(&cfg, &pkg, &content));
                }
            }
            Err(e) => dialogs::error("Read Error", &format!("Could not read file:\n{e}")),
        }
    }

    fn trigger_clear_removed(&mut self) {
        if dialogs::confirm(
            "Confirm Clear Removed",
            "Clear rmpkgindex.toml on the remote server?",
        ) {
            let cfg = self.config();
            self.spawn_action("Clear Removed", move || clear_removed(&cfg));
        }
    }
}

impl eframe::App for PdtUiApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_tasks();
        if self.busy {
            ctx.request_repaint();
        }

        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("pdt-ui");
                ui.separator();
                ui.selectable_value(&mut self.tab, Tab::Packages, "Packages");
                ui.selectable_value(&mut self.tab, Tab::Promote, "Promote");
                ui.selectable_value(&mut self.tab, Tab::Auth, "Auth & Remote");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.busy {
                        ui.spinner();
                    }
                });
            });
        });

        egui::TopBottomPanel::bottom("log_bar")
            .resizable(true)
            .default_height(110.0)
            .show(ctx, |ui| {
                ui.label("Output");
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.log)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(f32::INFINITY)
                            .interactive(false),
                    );
                });
            });

        egui::CentralPanel::default().show(ctx, |ui| match self.tab {
            Tab::Packages => {
                ui.horizontal(|ui| {
                    let prev_source = self.index_source;
                    ui.selectable_value(
                        &mut self.index_source,
                        IndexSource::Installed,
                        "pkgindex.txt",
                    );
                    ui.selectable_value(
                        &mut self.index_source,
                        IndexSource::Removed,
                        "rmpkgindex.toml",
                    );
                    if self.index_source != prev_source {
                        self.selected_pkg = None;
                        if self.index_source == IndexSource::Removed
                            && !self.removed_raw_toml.is_empty()
                        {
                            self.manifest_preview = self.removed_raw_toml.clone();
                        } else {
                            self.manifest_preview.clear();
                        }
                    }

                    let refresh_label = match self.index_source {
                        IndexSource::Installed => "Refresh pkgindex.txt",
                        IndexSource::Removed => "Refresh rmpkgindex.toml",
                    };
                    if ui
                        .add_enabled(!self.busy, egui::Button::new(refresh_label))
                        .clicked()
                    {
                        self.spawn_refresh_active_index();
                    }

                    ui.label("Filter:");
                    ui.text_edit_singleline(&mut self.filter);

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(!self.busy, egui::Button::new("Clear Removed"))
                            .clicked()
                        {
                            self.trigger_clear_removed();
                        }
                        if ui
                            .add_enabled(!self.busy, egui::Button::new("Push .oyup..."))
                            .clicked()
                        {
                            self.trigger_push_oyup();
                        }
                    });
                });
                ui.separator();

                ui.columns(2, |cols| {
                    let list_title = match self.index_source {
                        IndexSource::Installed => "Installed Index",
                        IndexSource::Removed => "Removed Packages",
                    };
                    cols[0].heading(list_title);
                    egui::ScrollArea::vertical()
                        .id_salt("pkg_list")
                        .show(&mut cols[0], |ui| {
                            let source_list = match self.index_source {
                                IndexSource::Installed => &self.packages,
                                IndexSource::Removed => &self.removed_packages,
                            };
                            let q = self.filter.to_lowercase();
                            let to_load: Vec<String> = source_list
                                .iter()
                                .filter(|p| q.is_empty() || p.to_lowercase().contains(&q))
                                .cloned()
                                .collect();
                            for pkg in to_load {
                                let selected = self.selected_pkg.as_deref() == Some(pkg.as_str());
                                if ui.selectable_label(selected, &pkg).clicked() && !self.busy {
                                    self.spawn_fetch_manifest(pkg);
                                }
                            }
                        });

                    let preview_title = self
                        .selected_pkg
                        .as_deref()
                        .map(|p| format!("{p}.oyup"))
                        .unwrap_or_else(|| match self.index_source {
                            IndexSource::Installed => "Manifest Preview".to_string(),
                            IndexSource::Removed => "rmpkgindex.toml Preview".to_string(),
                        });
                    cols[1].heading(preview_title);
                    egui::ScrollArea::vertical()
                        .id_salt("manifest_view")
                        .show(&mut cols[1], |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut self.manifest_preview)
                                    .font(egui::TextStyle::Monospace)
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(20),
                            );
                        });
                });
            }

            Tab::Promote => {
                let mut slot_to_fetch: Option<String> = None;
                let mut batch_to_fetch: Option<(String, String)> = None;

                egui::Grid::new("promote_grid")
                    .num_columns(3)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label("Slot:");
                        egui::ComboBox::from_id_salt("slot_dropdown")
                            .selected_text(if self.selected_slot.is_empty() {
                                "Select a slot..."
                            } else {
                                &self.selected_slot
                            })
                            .show_ui(ui, |ui| {
                                for slot in &self.available_slots {
                                    let prev = self.selected_slot.clone();
                                    if ui
                                        .selectable_value(
                                            &mut self.selected_slot,
                                            slot.clone(),
                                            slot,
                                        )
                                        .clicked()
                                        && prev != self.selected_slot
                                    {
                                        self.available_batches.clear();
                                        self.selected_batch.clear();
                                        self.batch_items.clear();
                                        self.merge_entries.clear();
                                        slot_to_fetch = Some(self.selected_slot.clone());
                                    }
                                }
                            });
                        if ui
                            .add_enabled(!self.busy, egui::Button::new("Refresh Slots"))
                            .clicked()
                        {
                            self.spawn_fetch_slots();
                        }
                        ui.end_row();

                        ui.label("Batch ID:");
                        let batch_selected_text = if self.selected_batch.is_empty() {
                            "Select a batch...".to_string()
                        } else {
                            self.batch_label(&self.selected_batch)
                        };
                        egui::ComboBox::from_id_salt("batch_dropdown")
                            .selected_text(batch_selected_text)
                            .show_ui(ui, |ui| {
                                for batch in &self.available_batches {
                                    let prev = self.selected_batch.clone();
                                    let label = self.batch_label(batch);
                                    if ui
                                        .selectable_value(
                                            &mut self.selected_batch,
                                            batch.clone(),
                                            label,
                                        )
                                        .clicked()
                                        && prev != self.selected_batch
                                        && !self.selected_slot.is_empty()
                                    {
                                        self.batch_items.clear();
                                        batch_to_fetch = Some((
                                            self.selected_slot.clone(),
                                            self.selected_batch.clone(),
                                        ));
                                    }
                                }
                            });
                        if ui
                            .add_enabled(
                                !self.busy && !self.selected_slot.is_empty(),
                                egui::Button::new("Refresh Batches"),
                            )
                            .clicked()
                        {
                            slot_to_fetch = Some(self.selected_slot.clone());
                        }
                        ui.end_row();
                    });

                if let Some(slot) = slot_to_fetch {
                    self.spawn_fetch_batches_and_merge_log(slot);
                } else if let Some((slot, batch_id)) = batch_to_fetch {
                    self.spawn_fetch_batch_items(slot, batch_id);
                }

                ui.add_space(12.0);
                if ui
                    .add_enabled(
                        !self.busy
                            && !self.selected_slot.is_empty()
                            && !self.selected_batch.is_empty(),
                        egui::Button::new("Promote Batch"),
                    )
                    .clicked()
                {
                    let msg = format!(
                        "Promote batch '{}' for slot '{}'?",
                        self.selected_batch, self.selected_slot
                    );
                    if dialogs::confirm("Confirm Promote", &msg) {
                        let cfg = self.config();
                        let target_user = self.selected_slot.clone();
                        let batch_id = self.selected_batch.clone();
                        self.spawn_action("Promote", move || {
                            promote_batch(&cfg, &target_user, &batch_id)
                        });
                    }
                }

                ui.add_space(12.0);
                ui.separator();
                ui.heading("Staged Packages in Batch");
                if self.selected_batch.is_empty() {
                    ui.label("Select a batch to inspect staged packages.");
                } else if self.batch_items.is_empty() {
                    ui.label(format!(
                        "No staged files found in batch '{}' (already promoted or empty).",
                        self.selected_batch
                    ));
                } else {
                    for item in &self.batch_items {
                        let prefix = if item.kind == "remove" {
                            "REMOVE"
                        } else {
                            "MANIFEST"
                        };
                        ui.monospace(format!("[{prefix}] {} ({})", item.pkg, item.file));
                    }
                }

                ui.add_space(12.0);
                ui.separator();
                ui.heading("Merge Log Changes (merge.txt)");

                if let Some(entry) = self.merge_entries.get(&self.selected_batch) {
                    ui.label(format!(
                        "Matched batch {} ({})",
                        entry.timestamp, entry.utc
                    ));
                    for change in &entry.changes {
                        ui.monospace(change);
                    }
                } else if !self.merge_entries.is_empty() {
                    ui.label("No exact timestamp match for selected batch; recent slot merges:");
                    let mut recent: Vec<&MergeEntry> = self.merge_entries.values().collect();
                    recent.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
                    egui::ScrollArea::vertical()
                        .id_salt("merge_history")
                        .show(ui, |ui| {
                            for entry in recent.into_iter().take(10) {
                                ui.strong(format!("{} ({})", entry.timestamp, entry.utc));
                                for change in &entry.changes {
                                    ui.monospace(format!("  {change}"));
                                }
                            }
                        });
                } else {
                    ui.label("No merge records loaded for this slot.");
                }
            }

            Tab::Auth => {
                egui::Grid::new("auth_grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label("Remote URL:");
                        ui.text_edit_singleline(&mut self.remote);
                        ui.end_row();

                        ui.label("Pushed repo:");
                        ui.text_edit_singleline(&mut self.pushed_repo);
                        ui.end_row();

                        ui.label("X-Pdt-User:");
                        ui.text_edit_singleline(&mut self.user);
                        ui.end_row();

                        ui.label("Bearer token:");
                        ui.add(egui::TextEdit::singleline(&mut self.token).password(true));
                        ui.end_row();
                    });

                ui.add_space(12.0);
                if ui
                    .add_enabled(!self.busy, egui::Button::new("Save auth.toml"))
                    .clicked()
                {
                    self.save_auth();
                }
            }
        });
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([960.0, 640.0]),
        ..Default::default()
    };
    eframe::run_native(
        "pdt-ui",
        options,
        Box::new(|_cc| Ok(Box::new(PdtUiApp::default()))),
    )
}