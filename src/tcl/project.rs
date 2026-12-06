use super::data::Data;
use super::savefile::{FileGroupSource, RelPathBuf};
use crate::vhdl::{Hierarchy, QualifiedName, Signal, SignalMode, hierarchy};

use molt::{ContextID, Exception, Interp, MoltResult, Value, check_args, molt_err, molt_ok};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::str::FromStr;

/// Describes an entry in the project hierarchy
#[derive(Debug, Clone)]
pub struct ProjectEntry {
    /// entry path
    pub path: String,
    /// label name
    pub label: String,
    /// library name
    pub library: String,
    /// entity name
    pub entity: String,
    /// ghdl module
    pub ghdl_module: ghdl_sys::Module,
    /// list of instantiated entities
    pub children: Vec<ProjectEntry>,
}

/// string conversion
impl std::fmt::Display for ProjectEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.label.is_empty() {
            write!(f, "{}", self.entity)
        } else {
            write!(f, "{} ({})", self.label, self.entity)
        }
    }
}

/// generic import function
pub fn import_file(tcl_data: &mut Data, file: &FileGroupSource) -> Result<String, String> {
    match file {
        FileGroupSource::VhdlLs(rel_path) => {
            let filepath: PathBuf = rel_path.to_owned().into();
            let filename = filepath.to_string_lossy();

            match crate::vhdl::Project::from_vhdl_ls_toml(&filepath) {
                Ok(project) => {
                    tcl_data.vhdl_project = Some(project);
                    tracing::event!(tracing::Level::INFO, "imported vhdl_ls file {}", filename);
                    Ok(filename.into())
                }
                Err(msg) => Err(format!("Error loading project {}: {}", filename, msg)),
            }
        }
    }
}

/// recreate VHDL hierarchy
pub fn recreate_hierarchy(tcl_data: &mut Data, filename: &str) -> Result<(), String> {
    let fname_in_error_message = if filename.is_empty() {
        String::new()
    } else {
        format!(" for file '{}'", filename)
    };
    tracing::event!(tracing::Level::DEBUG, "creating vhdl hierarchy");
    match hierarchy::Hierarchy::build(tcl_data.vhdl_project.as_ref().unwrap()) {
        Ok(hierarchy) => tcl_data.vhdl_hierarchy = Some(hierarchy),
        Err(msg) => {
            Err(format!(
                "Error creating project hierarchy{}: {}",
                fname_in_error_message, msg
            ))?;
        }
    }
    let hierarchy = tcl_data.vhdl_hierarchy.as_ref().unwrap();

    // look for a module instantiating a fcapzero core
    let top_levels = hierarchy.capz_instantiators(vec!["fcapz_ela_polarfire".to_owned()]);

    let num_top_levels = top_levels.len();
    tracing::event!(
        tracing::Level::INFO,
        filename,
        num_top_levels,
        "top levels found"
    );

    if num_top_levels == 0 {
        Err(format!(
            "No entity instantiating am fpgacapzero core has been found in project{}",
            fname_in_error_message
        ))?;
    }

    //tcl_data.project_entries =
    let entries: Result<Vec<ProjectEntry>, String> = top_levels
        .iter()
        .map(|top_level| {
            let design = tcl_data
                .vhdl_project
                .as_ref()
                .unwrap()
                .ghdl_synthesize(&top_level.parent.to_string())?;
            let top_entity = design.top_entity();
            Ok(ProjectEntry {
                path: String::new(),
                label: String::new(),
                library: top_level.parent.library.clone(),
                entity: top_level.parent.name.clone(),
                ghdl_module: top_entity,
                children: create_children_entries(hierarchy, &top_level.parent, "", &top_entity),
            })
        })
        .collect();

    match entries {
        Ok(parsed_entries) => tcl_data.project_entries = parsed_entries,
        Err(msg) => Err(format!(
            "error while synthesizing project{}: {}",
            fname_in_error_message, msg
        ))?,
    };

    tracing::event!(
        tracing::Level::INFO,
        "hierarchy recreated{}",
        fname_in_error_message
    );
    tcl_data.send_new_hierarchy(tcl_data.project_entries.clone());

    Ok(())
}

/// import a file and recreate a hierarchy in one go, returning a Molt result
pub fn import_and_recreate_hierarchy(tcl_data: &mut Data, file: &FileGroupSource) -> MoltResult {
    let filename = import_file(tcl_data, file).map_err(|e| Exception::molt_err(Value::from(e)))?;

    match recreate_hierarchy(tcl_data, &filename) {
        Ok(_) => molt_ok!(),
        Err(e) => molt_err!(e),
    }
}

/// install custom TCL commands from this file
pub fn install_tcl(interpreter: &mut molt::Interp, data_id: molt::ContextID) {
    interpreter.add_context_command("new_project", cmd_new_project, data_id);
    interpreter.add_context_command("import_vhdl_ls", cmd_import_vhdl_ls, data_id);
    interpreter.add_context_command("select_instance", cmd_select_instance, data_id);
    interpreter.add_context_command("change_probe", cmd_change_probe, data_id);
}

/// clear the project
fn cmd_new_project(interp: &mut Interp, context_id: ContextID, argv: &[Value]) -> MoltResult {
    check_args(1, argv, 1, 1, "")?;

    tracing::event!(tracing::Level::INFO, "clear project");

    let tcl_data: &mut Data = interp.context(context_id);

    tcl_data.vhdl_project = None;
    tcl_data.vhdl_hierarchy = None;
    tcl_data.project_entries = Vec::new();
    tcl_data.save_file = Default::default();

    tcl_data.send_new_hierarchy(Vec::new());
    tcl_data.send_selected_instance(
        String::new(),
        Vec::new(),
        Vec::new(),
        vhdl_lang::Source::inline(std::path::Path::new("empty.vhd"), ""),
        Default::default(),
    );
    tcl_data.send_update_savefile_path(None);
    molt_ok!()
}

/// import project from a vhdl_ls.toml file
fn cmd_import_vhdl_ls(interp: &mut Interp, context_id: ContextID, argv: &[Value]) -> MoltResult {
    let tracing_span = tracing::span!(tracing::Level::DEBUG, "tcl command import_vhdl_ls");
    let _enter = tracing_span.enter();

    check_args(1, argv, 2, 2, "filename")?;

    let tcl_data: &mut Data = interp.context(context_id);
    let filepath = PathBuf::from(&argv[1].to_string());

    let source = FileGroupSource::VhdlLs(RelPathBuf::new(filepath));
    import_and_recreate_hierarchy(tcl_data, &source)?;

    tcl_data.save_file.sources.push(source);
    molt_ok!()
}

fn create_children_entries(
    hierarchy: &Hierarchy,
    parent: &QualifiedName,
    parent_path: &str,
    ghdl_entity: &ghdl_sys::Module,
) -> Vec<ProjectEntry> {
    tracing::event!(
        tracing::Level::DEBUG,
        "looking into childrens of {}",
        parent
    );

    let ghdl_instances: BTreeMap<String, ghdl_sys::Module> = ghdl_entity
        .instances()
        .iter()
        .map(|instance| (instance.name(), instance.module()))
        .collect();

    hierarchy
        .children_of(parent)
        .iter()
        .filter_map(|instantiation| {
            // we need to convert from an Instantiation object from the vhdl module to something
            // useful for the GUI: a ProjectEntry
            let path = format!("{}.{}", parent_path, instantiation.label);
            let ghdl_label = instantiation.label.replace(".", "_");

            // we'll only keep the instance if we also find it in the synthesized project
            if let Some(child_module) = ghdl_instances.get(&ghdl_label) {
                tracing::event!(
                    tracing::Level::DEBUG,
                    "found ghdl instance for {}",
                    ghdl_label
                );

                Some(ProjectEntry {
                    path: path.clone(),
                    label: instantiation.label.clone(),
                    library: instantiation.child.library.clone(),
                    entity: instantiation.child.name.clone(),
                    ghdl_module: child_module.to_owned(),
                    children: create_children_entries(
                        hierarchy,
                        &instantiation.child,
                        &path,
                        child_module,
                    ),
                })
            } else {
                tracing::event!(
                    tracing::Level::DEBUG,
                    "did not find ghdl instance for {}",
                    ghdl_label
                );
                None
            }
        }) // remove the "None" entries and take them out of the option object
        .collect()
}

/// look for a project entry with a given path, looking through all children.
/// If everything is right, should return only one element
fn find_project_entry(entries: Vec<ProjectEntry>, instance_path: &str) -> Vec<ProjectEntry> {
    let found_entities: Vec<ProjectEntry> = entries
        .iter()
        .filter(|entry| entry.path == instance_path)
        .cloned()
        .collect();

    entries.iter().fold(found_entities, |entities, parent| {
        [
            entities,
            find_project_entry(parent.children.clone(), instance_path),
        ]
        .concat()
    })
}

/// select an instance in the project
fn cmd_select_instance(interp: &mut Interp, context_id: ContextID, argv: &[Value]) -> MoltResult {
    check_args(1, argv, 2, 2, "instance_path")?;
    let tcl_data: &mut Data = interp.context(context_id);
    let instance_path = argv[1].to_string();

    // find the path in our list
    let found_entities = find_project_entry(tcl_data.project_entries.clone(), &instance_path);

    if found_entities.is_empty() {
        molt_err!(format!("entity {instance_path} not found"))
    } else {
        if found_entities.len() > 1 {
            tracing::event!(
                tracing::Level::ERROR,
                "found {} different entries with path {}",
                found_entities.len(),
                instance_path
            );
        }
        let entry = found_entities.first().unwrap();
        let name = QualifiedName {
            library: entry.library.clone(),
            name: entry.entity.clone(),
        };
        let signals_and_ports = if let Some(hierarchy) = &tcl_data.vhdl_hierarchy {
            hierarchy.ports_and_signals(&name)
        } else {
            Vec::new()
        };

        // go through each signal and port and try to find them in the ghdl synthesis
        let ghdl_inputs = entry.ghdl_module.inputs();
        let ghdl_outputs = entry.ghdl_module.outputs();
        let ghdl_signals = entry.ghdl_module.signals();
        let signals_and_ports: Vec<Signal> = signals_and_ports
            .iter()
            .map(|signal| {
                // try to find the signal in the ghdl synthesis
                let ghdl_list = match signal.mode {
                    SignalMode::In => &ghdl_inputs,
                    SignalMode::Out => &ghdl_outputs,
                    SignalMode::InOut => &ghdl_outputs,
                    _ => &ghdl_signals,
                };

                let begin_pattern = format!("{}[", signal.name);
                let new_size = ghdl_list.iter().fold(0, |size, ghdl_sig| {
                    size + if (ghdl_sig.name == signal.name)
                        || (ghdl_sig.name.starts_with(&begin_pattern))
                    {
                        ghdl_sig.width
                    } else {
                        0
                    }
                });

                Signal {
                    name: signal.name.clone(),
                    mode: signal.mode.clone(),
                    signal_type: signal.signal_type.clone(),
                    size: new_size,
                    resolved_type: signal.resolved_type.clone(),
                }
            })
            // take away signals and ports with null width (possibly optimized away)
            .filter(|sig| sig.size > 0)
            .collect();

        let probes = match tcl_data.save_file.project_probes.find_path(&instance_path) {
            Some(entity) => entity.probes.clone(),
            None => Vec::new(),
        };

        let (source, source_view) = if let Some(hierarchy) = &tcl_data.vhdl_hierarchy {
            hierarchy.source(&name)
        } else {
            (
                vhdl_lang::Source::inline(std::path::Path::new(""), ""),
                crate::gui::SourceView::default(),
            )
        };
        tcl_data.send_selected_instance(
            instance_path,
            signals_and_ports,
            probes,
            source,
            source_view,
        );
        molt_ok!()
    }
}

/// change a probe in a select an instance in the project
fn cmd_change_probe(interp: &mut Interp, context_id: ContextID, argv: &[Value]) -> MoltResult {
    check_args(1, argv, 4, 4, "instance_path signal_name probe_type")?;
    let tcl_data: &mut Data = interp.context(context_id);
    let instance_path = argv[1].to_string();
    let signal_name = argv[2].to_string();

    let probe_entity = tcl_data
        .save_file
        .project_probes
        .find_path_mut(&instance_path);
    match crate::probes::probe::ProbeChannel::from_str(&argv[3].to_string()) {
        Err(_) => {
            if argv[3].to_string().to_lowercase() == "none" {
                // remove signal from the list, if found
                probe_entity.probes.retain(|p| p.signal_name != signal_name);
            } else {
                molt_err!("change_probe: unknown probe type {}", argv[3])?;
            }
        }
        Ok(channel) => {
            // try to find the probe in the list
            match probe_entity
                .probes
                .iter_mut()
                .find(|p| p.signal_name == signal_name)
            {
                Some(probe) => {
                    tracing::event!(
                        tracing::Level::DEBUG,
                        instance_path,
                        signal_name,
                        channel = channel.to_string(),
                        "modifying existing probe"
                    );
                    probe.channel = channel;
                }
                None => probe_entity.probes.push(crate::probes::Probe {
                    channel,
                    signal_name,
                }),
            }
        }
    }
    // send the updated probes list back to the GUI
    let probes = probe_entity.probes.clone();
    tcl_data.send_update_probes(instance_path, probes);
    molt_ok!()
}
