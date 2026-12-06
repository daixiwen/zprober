static NO_DEFAULT_FILE: Option<&std::path::Path> = None;
static ZPROBER_EXTENSION: &str = "zprb";

/// Window menu bar
pub fn menu_bar(ui: &mut egui::Ui, context: &mut crate::app::ZProberAppContext) {
    egui::Panel::top("menu").show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label("ZProber");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::LEFT), |ui| {
                egui::widgets::global_theme_preference_buttons(ui);
                egui::MenuBar::new().ui(ui, |ui| {
                    ui.menu_button("File", |ui| {
                        if ui.button("New").clicked() {
                            context.execute_tcl("new_project")
                        }
                        if ui.button("Open").clicked()
                            && let Some(path) = context.file_dialog(
                                false,
                                "Project to open",
                                NO_DEFAULT_FILE,
                                Some("Zprober save file"),
                                &[ZPROBER_EXTENSION],
                            )
                        {
                            context.execute_tcl(&format!(
                                "load_project {{{}}}",
                                path.to_string_lossy()
                            ))
                        }
                        if let Some(current_file) = &context.volatile.current_project_file
                            && ui.button("Save").clicked()
                        {
                            context.execute_tcl(&format!(
                                "save_project {{{}}}",
                                current_file.to_string_lossy()
                            ))
                        }
                        if ui.button("Save As ...").clicked()
                            && let Some(path) = context
                                .file_dialog(
                                    true,
                                    "Save project",
                                    context.volatile.current_project_file.clone(),
                                    Some("Zprober save file"),
                                    &[ZPROBER_EXTENSION],
                                )
                                .as_mut()
                        {
                            // if a file name without extension was returned, add it
                            if path.extension().is_none() {
                                path.add_extension(ZPROBER_EXTENSION);
                            }
                            context.execute_tcl(&format!(
                                "save_project {{{}}}",
                                path.to_string_lossy()
                            ))
                        }
                        ui.separator();
                        ui.menu_button("Import", |ui| {
                            if ui.button("from vhdl_ls.toml ...").clicked()
                                && let Some(path) = context.file_dialog(
                                    false,
                                    "choose VHDL LS project file",
                                    NO_DEFAULT_FILE,
                                    Some("toml"),
                                    &["toml"],
                                )
                            {
                                context.execute_tcl("new_project");
                                context.execute_tcl(&format!(
                                    "import_vhdl_ls {{{}}}",
                                    path.to_string_lossy()
                                ))
                            }
                        });
                        if ui.button("Quit").clicked() {
                            ui.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });
                    ui.menu_button("View", |ui| {
                        if ui.button("Reset Layout").clicked() {
                            context.execute_tcl("reset_layout");
                        }
                    });
                });
            });
        });
    });
}
