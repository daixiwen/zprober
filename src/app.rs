use egui_tracing::tracing_subscriber::layer::SubscriberExt;
use egui_tracing::tracing_subscriber::util::SubscriberInitExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use tracing::{Level, event};

use crate::gui::{self, panes};
use crate::tcl::interpreter::MsgFromTcl;

/// the application root class, both persistent and non persistent
/// data for the GUI
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ZProberApp {
    pub tiles_tree: egui_tiles::Tree<panes::Pane>,
    pub context: ZProberAppContext,
}

pub struct ConsoleFifo {
    sender: mpsc::Sender<String>,
    receiver: mpsc::Receiver<String>,
}

impl Default for ConsoleFifo {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();

        ConsoleFifo { sender, receiver }
    }
}

impl ConsoleFifo {
    fn send(&self, msg: &str) {
        self.sender
            .send(msg.to_owned())
            .expect("console channel closed");
    }
    fn receive(&self) -> Option<String> {
        self.receiver.try_recv().ok()
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct ZProberAppContext {
    pub settings: panes::Settings,
    pub console: gui::console::ConsoleWindow,

    pub file_selector_path: PathBuf,

    #[serde(skip)]
    pub volatile: ZProberAppContextVolatile,
}

/// volatile part of the app context, the part that is not saved on disc between runs
#[derive(Default)]
pub struct ZProberAppContextVolatile {
    console_channel: ConsoleFifo,
    pub collector: egui_tracing::EventCollector,
    tcl: crate::tcl::interpreter::Interpreter,

    pub project_entries: Vec<crate::tcl::project::ProjectEntry>,
    pub project_probes: crate::probes::entity::Entity,
    pub selected_path: String,
    pub signals: Vec<crate::vhdl::hierarchy::Signal>,
    pub probes: Vec<crate::probes::Probe>,
    pub source: Option<vhdl_lang::Source>,
    pub source_view: Option<crate::gui::SourceView>,
    pub source_view_signal_popup_name: Option<String>,
    pub source_view_signal_popup_position: egui::Pos2,
    pub source_view_signal_probe: Option<crate::probes::ProbeChannel>,

    pub current_project_file: Option<PathBuf>,
}

impl ZProberAppContext {
    pub fn execute_tcl(&self, cmd: &str) {
        self.volatile.console_channel.send(cmd);
        self.volatile.tcl.execute(cmd);
    }

    pub fn execute_tcl_noprint(&self, cmd: &str) {
        self.volatile.tcl.execute(cmd);
    }

    pub fn file_dialog<T: AsRef<Path>>(
        &mut self,
        is_save: bool,
        title: &str,
        default_file: Option<T>,
        filter_name: Option<&str>,
        filter_extensions: &[impl ToString],
    ) -> Option<PathBuf> {
        let default_file: Option<PathBuf> = default_file.map(|p| p.as_ref().to_owned());

        let dialog = rfd::FileDialog::new();
        let dialog = if let Some(filter) = filter_name {
            dialog.add_filter(filter, filter_extensions)
        } else {
            dialog
        };
        let dialog = dialog.add_filter("all", &["*"]);
        let dialog_path = if let Some(filepath) = &default_file
            && let Some(directory) = filepath.parent()
        {
            directory.to_owned()
        } else {
            self.file_selector_path.clone()
        };
        let dialog = dialog.set_directory(dialog_path);
        let dialog = if let Some(filepath) = &default_file
            && let Some(filename) = &filepath.file_name()
        {
            dialog.set_file_name(filename.to_string_lossy())
        } else {
            dialog
        };
        let dialog = dialog.set_title(title);

        let result = if is_save {
            dialog.save_file()
        } else {
            dialog.pick_file()
        };

        if let Some(picked_path) = &result
            && let Some(directory) = picked_path.parent()
        {
            self.file_selector_path = directory.to_owned();
        }

        result
    }
}

/// value for the context if no save is found on disk
impl Default for ZProberAppContext {
    fn default() -> Self {
        // create console
        let console = gui::console::ConsoleBuilder::new()
            .prompt(">> ")
            .history_size(20)
            .build();

        ZProberAppContext {
            settings: panes::Settings::new(),
            console,
            file_selector_path: std::env::home_dir().unwrap_or_default(),
            volatile: Default::default(),
        }
    }
}

impl Default for ZProberApp {
    fn default() -> Self {
        ZProberApp {
            tiles_tree: crate::gui::panes::create_panes(),
            context: Default::default(),
        }
    }
}

impl ZProberApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // create the application

        // try to get the previous context from persistent storage
        let app: ZProberApp = if let Some(storage) = cc.storage {
            eframe::get_value(storage, eframe::APP_KEY).unwrap_or_default()
        } else {
            Default::default()
        };

        // enable the tracing subscriber to write all traces in the pane
        egui_tracing::tracing_subscriber::registry()
            .with(app.context.volatile.collector.clone())
            .init();

        app.context
            .volatile
            .tcl
            .update_egui_context(cc.egui_ctx.clone());
        app
    }
}

impl eframe::App for ZProberApp {
    /// called when quitting and regularly: write the context to persistent storage
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, &self);
    }

    /// called on exit
    fn on_exit(&mut self) {
        // stop the TCL thread
        self.context.volatile.tcl.quit();
    }

    /// draw the GUI
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // check messages from the TCL thread
        while let Some(msg) = self.context.volatile.tcl.receive() {
            event!(Level::DEBUG, ?msg, "received message from TCL");
            match msg {
                MsgFromTcl::Write(msg) => {
                    self.context.console.write(&msg);
                }
                MsgFromTcl::CommandOk(result) => {
                    self.context.console.write(&result);
                    self.context.console.prompt();
                }
                MsgFromTcl::CommandError(result) => {
                    self.context.console.write(&format!("ERROR: {result}"));
                    self.context.console.prompt();
                }
                MsgFromTcl::NewProjectHierarchy(project_probes, entries) => {
                    self.context.volatile.project_probes = project_probes;
                    self.context.volatile.project_entries = entries;
                    self.context.volatile.selected_path = String::new();
                }
                MsgFromTcl::ResetGuiLayout => {
                    self.tiles_tree = crate::gui::panes::create_panes();
                }
                MsgFromTcl::SelectInstance(new_path, signals, probes, source, source_view) => {
                    self.context.volatile.selected_path = new_path;
                    self.context.volatile.signals = signals;
                    self.context.volatile.probes = probes;
                    self.context.volatile.source = Some(source);
                    self.context.volatile.source_view = Some(source_view);
                }
                MsgFromTcl::UpdateProbes(project_probes, probes_path, probes) => {
                    if probes_path == self.context.volatile.selected_path {
                        tracing::event!(tracing::Level::DEBUG, probes_path, "updating probes");
                        self.context.volatile.project_probes = project_probes;
                        self.context.volatile.probes = probes;
                    } else {
                        tracing::event!(
                            tracing::Level::DEBUG,
                            probes_path,
                            current_path = self.context.volatile.selected_path,
                            "ignoring probe update message"
                        );
                    }
                }
                MsgFromTcl::UpdateSaveFilePath(path_buf) => {
                    self.context.volatile.current_project_file = path_buf
                }
            }
        }

        // GUI
        crate::gui::menu::menu_bar(ui, &mut self.context);
        egui::CentralPanel::default().show(ui, |ui| {
            crate::gui::panes::tree_ui(ui, &mut self.tiles_tree, &mut self.context);
        });

        // if one of more TCL commands were executed from the GUI, write them in the console
        if let Some(cmd) = self.context.volatile.console_channel.receive() {
            self.context.console.write_nonl(&cmd);
        }
    }
}
